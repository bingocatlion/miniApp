//! Compatibility send routing and response construction.

use im_protocol::protocol::{
    peer, uk_message, uk_update, uk_updates, InputPeer, MessageZymixCtor,
    MessagesSendMessageRequest, MessagesSendMessageResponse, Peer, PeerChatCtor, PeerUserCtor,
    UkMessage, UkUpdate, UkUpdates, UpdateChannelTooLongCtor, UpdateNewMessageCtor,
    UpdatePtsChangedCtor, UpdatesCtor,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

use super::resolve_input_peer_with_default;
use crate::updates::types::UpdateMessage;

pub mod batch;
pub mod screenshot;
pub mod single;
pub mod store;

/// Authenticated account and storage coordinates of one compatibility send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendScope {
    pub app_id: i64,
    pub sender_id: i64,
    pub device_id: i64,
}

/// Where a send goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendTarget {
    /// The sender and each recipient get one account update.
    Users {
        /// Other users that get an update (the sender is not listed).
        recipients: Vec<i64>,
    },
    /// One channel update.
    Channel {
        /// Channel id.
        channel_id: i64,
    },
}

/// Who an update is for, with the numbers it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateTarget {
    /// User whose update stream gets the update; `0` for the channel update.
    pub user_id: i64,
    /// Id of the first message of the send (`MessageZymix.id`).
    pub message_id: i64,
    /// Pts of this update (for a channel: the last message's channel pts).
    pub pts: i64,
    /// Unix seconds of the send.
    pub date: i64,
}

/// Builds the update of one target.
pub type UpdateBuilder<'a> = dyn Fn(&UpdateTarget) -> UkUpdate + Send + Sync + 'a;

/// One update that is stored (or, for `pts_count == 0`, only to be published).
#[derive(Debug, Clone)]
pub struct WrittenUpdate {
    /// Target user (`0` for a channel update).
    pub user_id: i64,
    /// Pts of the update.
    pub pts: i64,
    /// Account seq of the update (`0` for a channel update).
    pub seq: i64,
    /// The update row (also the publish payload).
    pub message: UpdateMessage,
}

/// Outcome returned by the host persistence adapter.
#[derive(Debug, Clone)]
pub enum SendOutcome {
    /// New messages: everything is stored.
    Accepted {
        /// Message ids, in plan order.
        message_ids: Vec<i64>,
        /// Users: the sender's update first, then one per recipient in ascending user id. Channel: one update.
        updates: Vec<WrittenUpdate>,
        /// True when the caller still has to publish the updates (transactional store, after commit).
        publish_pending: bool,
    },
    /// An idempotent retry: nothing was written.
    Duplicate {
        /// Ids of the first send, in plan order.
        message_ids: Vec<i64>,
        /// Unix seconds of the first send.
        date: i64,
    },
}

/// Destination of a validated compatibility send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacySendPeer {
    /// A private conversation with this protocol user.
    User(i64),
    /// A group identified by its protocol chat ID.
    Chat(i64),
    /// A channel identified by its protocol channel ID.
    Channel(i64),
}

impl LegacySendPeer {
    /// Resolves the wire selector using the authenticated connection's account and app.
    fn resolve(input: &InputPeer, sender_id: i64, app_id: Option<i64>) -> ProtocolResult<Self> {
        let (peer, _) = resolve_input_peer_with_default(input, sender_id, app_id)?;
        match peer.kind {
            Some(peer::Kind::PeerUser(user)) => Ok(Self::User(user.user_id)),
            Some(peer::Kind::PeerChat(chat)) => Ok(Self::Chat(chat.chat_id)),
            Some(peer::Kind::PeerChannel(channel)) => Ok(Self::Channel(channel.channel_id)),
            _ => Err(ProtocolError::InvalidMessageFormat),
        }
    }

    /// Returns the peer kind and ID expected by the compatibility store and audit log.
    pub fn peer(self) -> (&'static str, i64) {
        match self {
            Self::User(id) => ("user", id),
            Self::Chat(id) => ("chat", id),
            Self::Channel(id) => ("channel", id),
        }
    }

    /// Selects the account or channel streams. The host supplies authorized chat recipients.
    pub fn target(
        self,
        chat_recipients: impl FnOnce(i64) -> ProtocolResult<Vec<i64>>,
    ) -> ProtocolResult<SendTarget> {
        Ok(match self {
            Self::User(user_id) => SendTarget::Users {
                recipients: vec![user_id],
            },
            Self::Chat(chat_id) => SendTarget::Users {
                recipients: chat_recipients(chat_id)?,
            },
            Self::Channel(channel_id) => SendTarget::Channel { channel_id },
        })
    }

    /// Builds the compatibility update for media, an album or forwarded messages.
    pub fn batch_update(self, pts: i64) -> UkUpdate {
        match self {
            Self::Channel(channel_id) => channel_too_long_update(channel_id, pts),
            _ => pts_changed_update(),
        }
    }

    /// Completes a batch send, using the last stored ID as the channel retry position.
    pub fn batch_receipt(
        self,
        outcome: SendOutcome,
        after_commit: impl FnOnce(i64, &[WrittenUpdate], bool) -> ProtocolResult<()>,
    ) -> ProtocolResult<(UkUpdate, i32)> {
        let (update, seq) = complete_send(
            outcome,
            |_, last_id, _| self.batch_update(last_id),
            after_commit,
        )?;
        let seq = if matches!(self, Self::Channel(_)) {
            0
        } else {
            seq
        };
        Ok((update, seq))
    }
}

/// An authenticated sender's decoded compatibility request.
pub struct LegacyTextSend {
    request: MessagesSendMessageRequest,
    destination: LegacySendPeer,
    sender_id: i64,
    app_id: Option<i64>,
}

impl LegacyTextSend {
    /// Decodes a request using the authenticated sender and the connection's application.
    pub fn decode(params: &[u8], sender_id: i64, app_id: Option<i64>) -> ProtocolResult<Self> {
        let request = MessagesSendMessageRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        if request.message.trim().is_empty() {
            return Err(ProtocolError::InvalidMessageFormat);
        }
        let input_peer = request
            .peer
            .as_ref()
            .ok_or_else(|| bad_request("peer is required"))?;
        let app_id = app_id.filter(|id| *id > 0);
        let destination = LegacySendPeer::resolve(input_peer, sender_id, app_id)?;
        Ok(Self {
            request,
            destination,
            sender_id,
            app_id,
        })
    }

    /// Borrows the request for the persistence and audit adapters.
    pub fn request(&self) -> &MessagesSendMessageRequest {
        &self.request
    }

    /// Returns the resolved peer as the store and audit log expect it.
    pub fn peer(&self) -> (&'static str, i64) {
        self.destination.peer()
    }

    /// Selects the account or channel streams for this send. The host authorizes and lists group members.
    pub fn target(
        &self,
        chat_recipients: impl FnOnce(i64) -> ProtocolResult<Vec<i64>>,
    ) -> ProtocolResult<SendTarget> {
        self.destination.target(chat_recipients)
    }

    /// Builds the wire update using the persisted position and the recipient's view of the peer.
    pub fn build_update(&self, target: &UpdateTarget) -> UkUpdate {
        let peer = match self.destination {
            LegacySendPeer::User(user_id) => user_peer(
                if target.user_id == self.sender_id {
                    user_id
                } else {
                    self.sender_id
                },
                self.app_id,
            ),
            LegacySendPeer::Chat(chat_id) => Peer {
                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                    chat_id,
                    app_id: self.app_id,
                })),
            },
            LegacySendPeer::Channel(channel_id) => {
                return channel_too_long_update(channel_id, target.pts)
            }
        };
        let message = UkMessage {
            kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                id: legacy_position(target.message_id.max(0)),
                from_id: Some(user_peer(self.sender_id, self.app_id)),
                peer_id: Some(peer),
                date: legacy_position(target.date.max(0)),
                payload: self.request.message.clone(),
            })),
        };
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(message),
                pts: legacy_position(target.pts.max(0)),
                pts_count: 1,
            })),
        }
    }

    /// Completes an accepted send or returns the original receipt for an idempotent retry.
    ///
    /// The host runs post-commit work only for newly accepted messages.
    pub fn receipt(
        &self,
        outcome: SendOutcome,
        after_commit: impl FnOnce(i64, &[WrittenUpdate], bool) -> ProtocolResult<()>,
    ) -> ProtocolResult<(UkUpdate, i32)> {
        complete_send(
            outcome,
            |message_id, _, date| {
                let (peer_type, peer_id) = self.destination.peer();
                tracing::debug!(
                    caller_id = self.sender_id,
                    peer_id,
                    peer_type,
                    message_id,
                    "messages.sendMessage idempotent retry"
                );
                let user_id = if matches!(self.destination, LegacySendPeer::Channel(_)) {
                    0
                } else {
                    self.sender_id
                };
                self.build_update(&UpdateTarget {
                    user_id,
                    message_id,
                    pts: message_id,
                    date,
                })
            },
            after_commit,
        )
    }
}

/// Builds a user peer in the sending connection's application scope.
fn user_peer(user_id: i64, app_id: Option<i64>) -> Peer {
    Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor { user_id, app_id })),
    }
}

/// Preserves the compatibility error code for malformed send requests.
fn bad_request(message: &str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

/// Selects the stored reply for a new send or reconstructs the update for a retry.
fn complete_send(
    outcome: SendOutcome,
    on_retry: impl FnOnce(i64, i64, i64) -> UkUpdate,
    after_commit: impl FnOnce(i64, &[WrittenUpdate], bool) -> ProtocolResult<()>,
) -> ProtocolResult<(UkUpdate, i32)> {
    match outcome {
        SendOutcome::Duplicate { message_ids, date } => {
            let first = message_ids.first().copied().unwrap_or_default();
            let last = message_ids.last().copied().unwrap_or_default();
            Ok((on_retry(first, last, date), 0))
        }
        SendOutcome::Accepted {
            message_ids,
            updates,
            publish_pending,
        } => {
            let top_message_id = message_ids.last().copied().unwrap_or_default();
            after_commit(top_message_id, &updates, publish_pending)?;
            let first = updates
                .first()
                .ok_or_else(|| ProtocolError::InternalError("send without updates".into()))?;
            Ok((first.message.update.clone(), legacy_position(first.seq)))
        }
    }
}

/// Encodes the text send response as a single compatibility update.
pub fn encode_text_send_receipt(update: UkUpdate, seq: i32) -> Vec<u8> {
    MessagesSendMessageResponse {
        result: Some(send_updates_receipt(update, seq)),
    }
    .encode_to_vec()
}

/// Wraps one update in the return shape shared by compatibility send RPCs.
pub fn send_updates_receipt(update: UkUpdate, seq: i32) -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![update],
            users: vec![],
            chats: vec![],
            date: chrono::Utc::now().timestamp() as i32,
            seq,
        })),
    }
}

/// Signals that channel readers should fetch updates through the specified channel position.
pub fn channel_too_long_update(channel_id: i64, pts: i64) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelTooLong(
            UpdateChannelTooLongCtor {
                channel_id,
                pts: Some(legacy_position(pts)),
            },
        )),
    }
}

/// Signals that account readers should request an update difference.
pub fn pts_changed_update() -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
    }
}

/// Narrows a persisted position to the range of the legacy wire field.
fn legacy_position(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{input_peer, InputPeer, InputPeerSelfCtor, InputPeerUserCtor};

    #[test]
    fn uses_the_last_channel_message_as_the_batch_retry_position() {
        let (update, seq) = LegacySendPeer::Channel(71)
            .batch_receipt(
                SendOutcome::Duplicate {
                    message_ids: vec![19, 20, 21],
                    date: 200,
                },
                |_, _, _| panic!("a retry must not publish or update dialogs"),
            )
            .unwrap();

        assert_eq!(seq, 0);
        assert_eq!(
            update.kind,
            Some(uk_update::Kind::UpdateChannelTooLong(
                UpdateChannelTooLongCtor {
                    channel_id: 71,
                    pts: Some(21),
                }
            ))
        );
    }

    #[test]
    fn publishes_only_a_committed_channel_batch_and_keeps_zero_response_seq() {
        let destination = LegacySendPeer::Channel(71);
        let stored_update = destination.batch_update(21);
        let mut commits = 0;
        let (update, seq) = destination
            .batch_receipt(
                SendOutcome::Accepted {
                    message_ids: vec![19, 20, 21],
                    updates: vec![WrittenUpdate {
                        user_id: 0,
                        pts: 21,
                        seq: 7,
                        message: UpdateMessage::with_legacy_defaults(
                            60,
                            Some(71),
                            0,
                            5,
                            21,
                            0,
                            7,
                            stored_update.clone(),
                        ),
                    }],
                    publish_pending: true,
                },
                |top_id, updates, publish_pending| {
                    commits += 1;
                    assert_eq!((top_id, updates[0].pts), (21, 21));
                    assert!(publish_pending);
                    Ok(())
                },
            )
            .unwrap();

        assert_eq!(commits, 1);
        assert_eq!(seq, 0);
        assert_eq!(update, stored_update);
    }

    #[test]
    fn rejects_blank_text_before_resolving_the_send_peer() {
        let request = MessagesSendMessageRequest {
            peer: Some(InputPeer {
                kind: Some(input_peer::Kind::InputPeerSelf(InputPeerSelfCtor {})),
            }),
            message: " \t\n".into(),
            ..Default::default()
        };
        assert!(matches!(
            LegacyTextSend::decode(&request.encode_to_vec(), 31, Some(47)),
            Err(ProtocolError::InvalidMessageFormat)
        ));
    }

    #[test]
    fn preserves_the_original_private_message_and_skips_post_commit_work_on_retry() {
        let request = MessagesSendMessageRequest {
            peer: Some(InputPeer {
                kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                    user_id: 29,
                    ..Default::default()
                })),
            }),
            message: "hello".into(),
            random_id: 19,
            ..Default::default()
        };
        let send = LegacyTextSend::decode(&request.encode_to_vec(), 31, Some(47)).unwrap();
        assert_eq!(send.peer(), ("user", 29));
        assert_eq!(send.request().random_id, 19);
        assert_eq!(
            send.target(|_| panic!("private send must not query chat membership"))
                .unwrap(),
            SendTarget::Users {
                recipients: vec![29]
            }
        );

        let (update, seq) = send
            .receipt(
                SendOutcome::Duplicate {
                    message_ids: vec![55],
                    date: 123,
                },
                |_, _, _| panic!("idempotent retry must not publish or update dialogs"),
            )
            .unwrap();
        let response =
            MessagesSendMessageResponse::decode(encode_text_send_receipt(update, seq).as_slice())
                .unwrap();
        let Some(uk_updates::Kind::Updates(result)) = response.result.unwrap().kind else {
            panic!("expected Updates receipt")
        };
        assert_eq!(result.seq, 0);
        let Some(uk_update::Kind::UpdateNewMessage(update)) = &result.updates[0].kind else {
            panic!("expected new-message update")
        };
        let Some(uk_message::Kind::MessageZymix(message)) =
            update.message.as_ref().unwrap().kind.as_ref()
        else {
            panic!("expected compatibility text message")
        };
        assert_eq!((message.id, message.date, update.pts), (55, 123, 55));
        assert_eq!(message.payload, "hello");
        for (value, user_id) in [(&message.from_id, 31), (&message.peer_id, 29)] {
            assert_eq!(
                value.as_ref().unwrap().kind,
                Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id,
                    app_id: Some(47),
                }))
            );
        }
    }
}
