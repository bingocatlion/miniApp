//! Authenticated basic-group metadata edits shared by native and Web clients.

use super::creation::{changed_scope, verified_scope};
use crate::{group_channel_session::SessionRpcTransport, SdkError, SdkResult};
use im_protocol::protocol::{
    input_peer, ApiMethodId, InputPeer, InputPeerChatCtor, MessagesEditChatAboutRequest,
    MessagesEditChatAboutResponse, MessagesEditChatTitleRequest, MessagesEditChatTitleResponse,
};
use prost::Message;

/// A single basic-group field supplied by the caller.
pub enum GroupInfoEdit<'a> {
    /// Change the title.
    Title(&'a str),
    /// Change the description, or clear it with an empty value.
    About(&'a str),
}

/// Sends one metadata edit through the verified gateway and checks its committed response.
pub async fn edit_basic_group_info(
    transport: &dyn SessionRpcTransport,
    group: i64,
    edit: GroupInfoEdit<'_>,
) -> SdkResult<()> {
    let scope = verified_scope(transport)?;
    if group <= 0 {
        return Err(SdkError::InvalidInput("invalid group ID".into()));
    }
    let (method, request) = match edit {
        GroupInfoEdit::Title(title) => (
            ApiMethodId::ApiMessagesEditchattitle,
            MessagesEditChatTitleRequest {
                chat_id: group,
                title: title.into(),
            }
            .encode_to_vec(),
        ),
        GroupInfoEdit::About(about) => (
            ApiMethodId::ApiMessagesEditchatabout,
            MessagesEditChatAboutRequest {
                peer: Some(InputPeer {
                    kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                        chat_id: group,
                        app_id: Some(scope.app_id),
                    })),
                }),
                about: about.into(),
            }
            .encode_to_vec(),
        ),
    };
    let response = transport.call_with_response(method as i32, request).await;
    if verified_scope(transport)? != scope {
        return Err(changed_scope());
    }
    let response = response?;
    let invalid = || SdkError::SerializationError("invalid group metadata confirmation".into());
    let confirmed = match edit {
        GroupInfoEdit::Title(_) => MessagesEditChatTitleResponse::decode(response.as_slice())
            .map_err(|_| invalid())?
            .result
            .and_then(|packet| packet.kind)
            .is_some(),
        GroupInfoEdit::About(_) => {
            MessagesEditChatAboutResponse::decode(response.as_slice())
                .map_err(|_| invalid())?
                .result
        }
    };
    if !confirmed {
        return Err(invalid());
    }
    tracing::debug!(
        app_id = scope.app_id,
        ?method,
        "confirmed group metadata edit"
    );
    Ok(())
}
