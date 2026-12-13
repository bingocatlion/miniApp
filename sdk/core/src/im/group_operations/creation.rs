//! Stable basic-group creation for both native and browser clients.

use std::collections::BTreeSet;

use crate::{
    group_channel_session::SessionRpcTransport, wire2_config::EnvelopeSyncScope, SdkError,
    SdkResult,
};
use im_protocol::{
    protocol::{
        input_user, ApiMethodId, ConversationKind, ConversationRef, InputUser, InputUserCtor,
        MessagesCreateChatRequest, MessagesCreateChatResponse,
    },
    wire2::control::MESSAGE_ENVELOPE_V2,
};
use prost::Message;
use uuid::Uuid;

/// Builds the immutable request shared by all clients of the stable creation RPC.
pub(super) fn creation_request(
    scope: &EnvelopeSyncScope,
    operation: Uuid,
    title: &str,
    users: &[i64],
) -> SdkResult<MessagesCreateChatRequest> {
    let owner = scope.account_user_id().ok_or_else(changed_scope)?;
    let title = title.trim();
    let users: BTreeSet<_> = users.iter().copied().filter(|id| *id != owner).collect();
    if operation.is_nil()
        || !(1..=255).contains(&title.chars().count())
        || title.contains('\0')
        || users.is_empty()
        || users.len() > 199
        || users.iter().any(|id| *id <= 0)
    {
        return Err(SdkError::InvalidInput(
            "invalid stable group creation operation".into(),
        ));
    }
    Ok(MessagesCreateChatRequest {
        title: title.into(),
        operation_id: Some(operation.to_string()),
        ttl_period: None,
        users: users
            .into_iter()
            .map(|id| scoped_user(id, scope.app_id))
            .collect(),
    })
}

/// Encodes an exact target in the verified application.
pub(super) fn scoped_user(user_id: i64, app_id: i64) -> InputUser {
    InputUser {
        kind: Some(input_user::Kind::InputUser(InputUserCtor {
            user_id,
            app_id: Some(app_id),
            access_hash: 0,
        })),
    }
}

/// Accepts the serving gateway's canonical group receipt, including explicit replay presence.
pub(super) fn confirmed_reference(bytes: &[u8]) -> SdkResult<ConversationRef> {
    let invalid = || SdkError::SerializationError("invalid stable group creation receipt".into());
    let response = MessagesCreateChatResponse::decode(bytes).map_err(|_| invalid())?;
    response
        .conversation
        .filter(|reference| {
            reference.kind == ConversationKind::Chat as i32
                && reference.id > 0
                && reference.user_lo == 0
                && reference.user_hi == 0
                && response.replayed.is_some()
        })
        .ok_or_else(invalid)
}

/// Submits the same stable creation operation again when the result is unknown.
pub async fn create_basic_group(
    transport: &dyn SessionRpcTransport,
    operation: Uuid,
    title: &str,
    users: &[i64],
) -> SdkResult<ConversationRef> {
    let scope = verified_scope(transport)?;
    let request = creation_request(&scope, operation, title, users)?;
    let response = transport
        .call_with_response(
            ApiMethodId::ApiMessagesCreatechat as i32,
            request.encode_to_vec(),
        )
        .await;
    if verified_scope(transport)? != scope {
        return Err(changed_scope());
    }
    let confirmed = confirmed_reference(&response?)?;
    tracing::debug!(
        app_id = scope.app_id,
        "confirmed stable basic-group operation"
    );
    Ok(confirmed)
}

/// Checks the complete live identity before using a negotiated stable group operation.
pub(super) fn verified_scope(transport: &dyn SessionRpcTransport) -> SdkResult<EnvelopeSyncScope> {
    let scope = transport
        .envelope_sync_scope()
        .filter(|_| transport.has_negotiated_capability(MESSAGE_ENVELOPE_V2))
        .ok_or_else(changed_scope)?;
    scope.validate(scope.app_id)?;
    Ok(scope)
}

/// Treats a lost or retired link as uncertain so the same operation can be retried.
pub(super) fn changed_scope() -> SdkError {
    SdkError::AuthenticationError(
        "stable group creation requires the verified Wire2 account".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::input_user;

    /// The stable operation includes only distinct, valid members of the authenticated application.
    #[test]
    fn should_build_a_canonical_group_request_with_full_width_member_ids() {
        let scope = EnvelopeSyncScope {
            app_id: 9_007_199_254_740_993,
            account_ref: "acct_9007199254740994".into(),
            device_ref: "test-device".into(),
        };
        let members = [
            9_007_199_254_740_996,
            9_007_199_254_740_994,
            9_007_199_254_740_995,
            9_007_199_254_740_996,
        ];
        let operation = Uuid::from_u128(17);
        let request = creation_request(&scope, operation, "  项目群  ", &members).unwrap();
        assert_eq!(request.title, "项目群");
        assert_eq!(
            request.operation_id.as_deref(),
            Some(operation.to_string().as_str())
        );
        assert_eq!(
            request
                .users
                .iter()
                .map(|user| match user.kind.as_ref().unwrap() {
                    input_user::Kind::InputUser(user) => (user.user_id, user.app_id),
                    _ => panic!("canonical member expected"),
                })
                .collect::<Vec<_>>(),
            [
                (members[2], Some(scope.app_id)),
                (members[0], Some(scope.app_id))
            ]
        );
        assert!(creation_request(&scope, operation, "群", &[members[1]]).is_err());
        assert!(creation_request(&scope, operation, "群", &[0]).is_err());
    }
}
