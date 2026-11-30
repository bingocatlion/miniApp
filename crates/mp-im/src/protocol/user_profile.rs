//! Wire2 display profile types and response encoding shared by IM hosts.

use im_protocol::protocol::{
    input_user, peer_notify_settings, peer_settings, user, user_full, users_user_full, InputUser,
    PeerNotifySettings, PeerNotifySettingsCtor, PeerSettings, PeerSettingsCtor, User, UserCtor,
    UserFull, UserFullCtor, UserStatus, UsersGetFullUserRequest, UsersUserFull, UsersUserFullCtor,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

#[cfg(feature = "postgres")]
pub mod postgres;

/// Display fields read from an active platform user in a verified IM application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformImUserProfile {
    pub nickname: Option<String>,
}

/// Decodes the requested protocol user, defaulting to the caller for the self form.
pub fn decode_full_user_target(params: &[u8], caller_id: i64) -> ProtocolResult<i64> {
    let request = UsersGetFullUserRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    Ok(request
        .id
        .as_ref()
        .and_then(extract_input_user_id)
        .filter(|id| *id > 0)
        .unwrap_or(caller_id))
}

/// Extracts a numeric protocol user ID from the explicit user forms.
pub fn extract_input_user_id(input: &InputUser) -> Option<i64> {
    match input.kind.as_ref()? {
        input_user::Kind::InputUser(user) => Some(user.user_id),
        input_user::Kind::InputUserFromMessage(user) => Some(user.user_id),
        input_user::Kind::InputExtendedUser(user) => user.user_id.parse::<i64>().ok(),
        _ => None,
    }
}

/// Builds the user projection with optional host-sourced account and presence fields.
pub fn display_user(
    protocol_user_id: i64,
    username: Option<&str>,
    name: Option<&str>,
    status: Option<UserStatus>,
) -> User {
    let mut segments = name.unwrap_or_default().split_whitespace();
    let first_name = segments.next().map(str::to_string);
    let remaining = segments.collect::<Vec<_>>().join(" ");
    let last_name = (!remaining.is_empty()).then_some(remaining);
    User {
        kind: Some(user::Kind::User(UserCtor {
            id: protocol_user_id,
            first_name,
            last_name,
            username: username.map(str::to_string),
            status,
            ..Default::default()
        })),
    }
}

/// Wraps the caller-visible projection in the existing full-user response format.
pub fn full_user_result(protocol_user_id: i64, user: User) -> UsersUserFull {
    let full_user = UserFull {
        kind: Some(user_full::Kind::UserFull(UserFullCtor {
            id: protocol_user_id,
            settings: Some(PeerSettings {
                kind: Some(peer_settings::Kind::PeerSettings(
                    PeerSettingsCtor::default(),
                )),
            }),
            notify_settings: Some(PeerNotifySettings {
                kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
                    PeerNotifySettingsCtor::default(),
                )),
            }),
            ..Default::default()
        })),
    };
    UsersUserFull {
        kind: Some(users_user_full::Kind::UsersUserFull(UsersUserFullCtor {
            full_user: Some(full_user),
            chats: vec![],
            users: vec![user],
        })),
    }
}
