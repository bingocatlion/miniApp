//! Compatibility screenshot notification requests and receipts.

use im_protocol::protocol::{
    input_reply_to, message_action, message_reply_header, uk_message, uk_update, MessageAction,
    MessageActionScreenshotTakenCtor, MessageReplyHeader, MessageReplyHeaderCtor,
    MessageServiceCtor, MessagesSendScreenshotNotificationRequest, UkMessage, UkUpdate,
    UpdateNewMessageCtor,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

use super::{
    bad_request, complete_send, legacy_position, user_peer, LegacySendPeer, SendOutcome,
    SendTarget, UpdateTarget, WrittenUpdate,
};

/// A validated private screenshot notification in the sending connection's app.
pub struct LegacyScreenshotSend {
    sender_id: i64,
    recipient_id: i64,
    app_id: Option<i64>,
    reply_id: i32,
    random_id: i64,
}

impl LegacyScreenshotSend {
    /// Decodes a notification and validates its private destination and reply reference.
    pub fn decode(params: &[u8], sender_id: i64, app_id: Option<i64>) -> ProtocolResult<Self> {
        let request = MessagesSendScreenshotNotificationRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let input_peer = request
            .peer
            .as_ref()
            .ok_or_else(|| bad_request("peer is required"))?;
        let reply = request
            .reply_to
            .as_ref()
            .ok_or_else(|| bad_request("reply_to is required"))?;
        if request.random_id == 0 {
            return Err(bad_request("random_id is required"));
        }
        let app_id = app_id.filter(|id| *id > 0);
        let recipient_id = match LegacySendPeer::resolve(input_peer, sender_id, app_id)? {
            LegacySendPeer::User(id) => id,
            LegacySendPeer::Channel(_) => {
                return Err(bad_request("channel peers are not supported"))
            }
            LegacySendPeer::Chat(_) => return Err(bad_request("invalid peer")),
        };
        let Some(input_reply_to::Kind::InputReplyToMessage(reply)) = reply.kind.as_ref() else {
            return Err(bad_request("reply_to message is required"));
        };
        if reply.reply_to_msg_id <= 0 {
            return Err(bad_request("reply_to_msg_id must be > 0"));
        }
        Ok(Self {
            sender_id,
            recipient_id,
            app_id,
            reply_id: reply.reply_to_msg_id,
            random_id: request.random_id,
        })
    }

    /// Returns the private recipient for the host's persistence and audit adapters.
    pub fn recipient_id(&self) -> i64 {
        self.recipient_id
    }

    /// Returns the positive protocol ID referenced by the screenshot notification.
    pub fn reply_id(&self) -> i32 {
        self.reply_id
    }

    /// Returns the nonzero client key for idempotent storage.
    pub fn random_id(&self) -> i64 {
        self.random_id
    }

    /// Selects the two account streams for the private service message.
    pub fn target(&self) -> SendTarget {
        SendTarget::Users {
            recipients: vec![self.recipient_id],
        }
    }

    /// Builds the compatibility service update with the destination and reply reference.
    pub fn build_update(&self, target: &UpdateTarget) -> UkUpdate {
        let message = UkMessage {
            kind: Some(uk_message::Kind::MessageService(MessageServiceCtor {
                out: Some(target.user_id == self.sender_id),
                media_unread: Some(true),
                silent: Some(true),
                id: legacy_position(target.message_id.max(0)),
                from_id: Some(user_peer(self.sender_id, self.app_id)),
                peer_id: Some(user_peer(self.recipient_id, self.app_id)),
                reply_to: Some(MessageReplyHeader {
                    kind: Some(message_reply_header::Kind::MessageReplyHeader(
                        MessageReplyHeaderCtor {
                            reply_to_msg_id: Some(self.reply_id),
                            ..Default::default()
                        },
                    )),
                }),
                date: legacy_position(target.date.max(0)),
                action: Some(MessageAction {
                    kind: Some(message_action::Kind::MessageActionScreenshotTaken(
                        MessageActionScreenshotTakenCtor {},
                    )),
                }),
                ..Default::default()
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

    /// Returns the stored sender update for a new send or rebuilds the original notification on retry.
    pub fn receipt(
        &self,
        outcome: SendOutcome,
        after_commit: impl FnOnce(i64, &[WrittenUpdate], bool) -> ProtocolResult<()>,
    ) -> ProtocolResult<(UkUpdate, i32)> {
        complete_send(
            outcome,
            |message_id, _, date| {
                self.build_update(&UpdateTarget {
                    user_id: self.sender_id,
                    message_id,
                    pts: message_id,
                    date,
                })
            },
            after_commit,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        input_peer, input_reply_to, InputPeer, InputPeerChannelCtor, InputReplyTo,
        InputReplyToMessageCtor, MessagesSendScreenshotNotificationRequest,
    };
    use im_protocol::ProtocolError;
    use prost::Message;

    #[test]
    fn rejects_a_channel_destination_before_creating_a_screenshot_notification() {
        let request = MessagesSendScreenshotNotificationRequest {
            peer: Some(InputPeer {
                kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                    channel_id: 71,
                    ..Default::default()
                })),
            }),
            reply_to: Some(InputReplyTo {
                kind: Some(input_reply_to::Kind::InputReplyToMessage(
                    InputReplyToMessageCtor {
                        reply_to_msg_id: 19,
                        ..Default::default()
                    },
                )),
            }),
            random_id: 31,
        };
        assert!(matches!(
            LegacyScreenshotSend::decode(&request.encode_to_vec(), 7, Some(61)),
            Err(ProtocolError::RpcError { code: 400, message }) if message == "channel peers are not supported"
        ));
    }
}
