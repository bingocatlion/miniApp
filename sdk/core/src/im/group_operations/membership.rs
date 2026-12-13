//! Stable membership operation contracts shared by native and browser clients.

use super::creation::{changed_scope, scoped_user, verified_scope};
use super::GroupInvitationStatus;
use crate::{
    group_channel_session::SessionRpcTransport, wire2_config::EnvelopeSyncScope, SdkError,
    SdkResult,
};
use im_protocol::protocol::{
    ApiMethodId, ConversationKind, MessagesAddChatUserRequest, MessagesAddChatUserResponse,
    MessagesDeleteChatUserRequest, MessagesDeleteChatUserResponse, MessagesEditChatAdminRequest,
    MessagesEditChatAdminResponse,
};
use prost::Message;
use uuid::Uuid;

/// A stable member mutation understood by the canonical group gateway.
#[derive(Clone, Copy)]
pub enum GroupMembershipChange {
    /// Add a user to the current roster.
    Invite,
    /// Remove a user from the current roster.
    Remove,
    /// Set or clear the user's administrator role.
    SetAdmin(bool),
}

const INVITE: i64 = 1;
const REMOVE: i64 = 2;
const ROLE_CHANGE: i64 = 3;

#[derive(Clone, Copy)]
#[repr(i64)]
pub(super) enum MembershipKind {
    Invitation = INVITE,
    Removal = REMOVE,
    RoleChange = ROLE_CHANGE,
}

impl MembershipKind {
    /// Resolves the queue discriminator and corresponding authenticated RPC together.
    pub(super) fn dispatch(kind: i64) -> Option<(Self, ApiMethodId)> {
        match kind {
            INVITE => Some((Self::Invitation, ApiMethodId::ApiMessagesAddchatuser)),
            REMOVE => Some((Self::Removal, ApiMethodId::ApiMessagesDeletechatuser)),
            ROLE_CHANGE => Some((Self::RoleChange, ApiMethodId::ApiMessagesEditchatadmin)),
            _ => None,
        }
    }
}

/// Encodes the stable request without narrowing the group or member coordinates.
pub(super) fn membership_request(
    scope: &EnvelopeSyncScope,
    operation: Uuid,
    group: i64,
    target: i64,
    change: GroupMembershipChange,
) -> SdkResult<(ApiMethodId, Vec<u8>)> {
    if operation.is_nil() || group <= 0 || target <= 0 {
        return Err(SdkError::InvalidInput(
            "invalid stable group membership operation".into(),
        ));
    }
    let user_id = Some(scoped_user(target, scope.app_id));
    let operation_id = Some(operation.to_string());
    Ok(match change {
        GroupMembershipChange::Invite => (
            ApiMethodId::ApiMessagesAddchatuser,
            MessagesAddChatUserRequest {
                chat_id: group,
                user_id,
                fwd_limit: 0,
                operation_id,
            }
            .encode_to_vec(),
        ),
        GroupMembershipChange::Remove => (
            ApiMethodId::ApiMessagesDeletechatuser,
            MessagesDeleteChatUserRequest {
                chat_id: group,
                user_id,
                revoke_history: None,
                operation_id,
            }
            .encode_to_vec(),
        ),
        GroupMembershipChange::SetAdmin(is_admin) => (
            ApiMethodId::ApiMessagesEditchatadmin,
            MessagesEditChatAdminRequest {
                chat_id: group,
                user_id,
                is_admin,
                operation_id,
            }
            .encode_to_vec(),
        ),
    })
}

/// Sends one stable membership operation through the authenticated group gateway.
pub async fn change_basic_group_membership(
    transport: &dyn SessionRpcTransport,
    operation: Uuid,
    group: i64,
    target: i64,
    change: GroupMembershipChange,
) -> SdkResult<GroupInvitationStatus> {
    let scope = verified_scope(transport)?;
    let (method, request) = membership_request(&scope, operation, group, target, change)?;
    let kind = match change {
        GroupMembershipChange::Invite => MembershipKind::Invitation,
        GroupMembershipChange::Remove => MembershipKind::Removal,
        GroupMembershipChange::SetAdmin(_) => MembershipKind::RoleChange,
    };
    let response = transport.call_with_response(method as i32, request).await;
    if verified_scope(transport)? != scope {
        return Err(changed_scope());
    }
    let outcome = confirmed_membership(kind, &response?, group)?;
    tracing::debug!(
        app_id = scope.app_id,
        "confirmed stable group membership operation"
    );
    Ok(outcome)
}

/// Accepts only an explicit committed outcome for the group in the original request.
pub(super) fn confirmed_membership(
    kind: MembershipKind,
    bytes: &[u8],
    group: i64,
) -> SdkResult<GroupInvitationStatus> {
    let invalid = || {
        SdkError::SerializationError(
            match kind {
                MembershipKind::Invitation => "invalid stable group invitation receipt",
                MembershipKind::Removal => "invalid stable group removal receipt",
                MembershipKind::RoleChange => "invalid stable group role change receipt",
            }
            .into(),
        )
    };
    let (conversation, replayed, changed, member_revision) = match kind {
        MembershipKind::Invitation => {
            let response = MessagesAddChatUserResponse::decode(bytes).map_err(|_| invalid())?;
            (
                response.conversation,
                response.replayed,
                response.changed,
                response.member_revision,
            )
        }
        MembershipKind::Removal => {
            let response = MessagesDeleteChatUserResponse::decode(bytes).map_err(|_| invalid())?;
            (
                response.conversation,
                response.replayed,
                response.changed,
                response.member_revision,
            )
        }
        MembershipKind::RoleChange => {
            let response = MessagesEditChatAdminResponse::decode(bytes).map_err(|_| invalid())?;
            if !response.result {
                return Err(invalid());
            }
            (
                response.conversation,
                response.replayed,
                response.changed,
                response.member_revision,
            )
        }
    };
    let conversation = conversation
        .filter(|reference| {
            reference.kind == ConversationKind::Chat as i32
                && reference.id == group
                && reference.user_lo == 0
                && reference.user_hi == 0
        })
        .filter(|_| replayed.is_some())
        .ok_or_else(invalid)?;
    let changed = changed.ok_or_else(invalid)?;
    let member_revision = member_revision
        .filter(|rev| *rev >= 0)
        .ok_or_else(invalid)?;
    Ok(GroupInvitationStatus::Completed {
        conversation,
        changed,
        member_revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{input_user, MessagesEditChatAdminRequest};
    use prost::Message;

    /// The canonical role request retains the explicit requested role, application and complete IDs.
    #[test]
    fn should_encode_a_precise_stable_group_membership_operation() {
        let scope = EnvelopeSyncScope {
            app_id: 901,
            account_ref: "acct_42".into(),
            device_ref: "device".into(),
        };
        let group = 9_007_199_254_740_993;
        let member = group + 2;
        let operation = Uuid::from_u128(51);
        let (method, bytes) = membership_request(
            &scope,
            operation,
            group,
            member,
            GroupMembershipChange::SetAdmin(false),
        )
        .unwrap();
        assert_eq!(method, ApiMethodId::ApiMessagesEditchatadmin);
        let request = MessagesEditChatAdminRequest::decode(bytes.as_slice()).unwrap();
        assert_eq!(request.chat_id, group);
        assert_eq!(request.operation_id, Some(operation.to_string()));
        assert!(!request.is_admin);
        let Some(input_user::Kind::InputUser(user)) = request.user_id.unwrap().kind else {
            panic!("canonical member")
        };
        assert_eq!(
            (user.user_id, user.app_id, user.access_hash),
            (member, Some(scope.app_id), 0)
        );
    }
}
