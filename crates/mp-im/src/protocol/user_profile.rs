//! Wire2 display profile types and response encoding shared by IM hosts.

use im_protocol::protocol::{
    input_user, peer_notify_settings, peer_settings, user, user_full, user_status, users_user_full,
    InputUser, PeerNotifySettings, PeerNotifySettingsCtor, PeerSettings, PeerSettingsCtor, User,
    UserCtor, UserFull, UserFullCtor, UserStatus, UserStatusOfflineCtor, UserStatusOnlineCtor,
    UsersGetFullUserRequest, UsersGetFullUserResponse, UsersUserFull, UsersUserFullCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use uuid::Uuid;

use super::auth_scope::auth_session_scope_from_context;

#[cfg(feature = "postgres")]
pub mod postgres;

/// Display fields read from an active platform user in a verified IM application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformImUserProfile {
    pub nickname: Option<String>,
}

/// Compatibility profile fields read from a legacy account mapping.
pub struct LegacyImUserProfile {
    pub username: String,
    pub real_name: Option<String>,
}

/// Profile queries and local connection presence supplied by the compatibility host.
pub trait FullUserHost {
    /// Reads the target through the tenant and application projection.
    fn read_platform_profile(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        target: i64,
    ) -> ProtocolResult<Option<PlatformImUserProfile>>;

    /// Reads the target from the legacy account directory.
    fn read_legacy_profile(&self, target: i64) -> ProtocolResult<LegacyImUserProfile>;

    /// Reads local presence for one verified application or a legacy unscoped account.
    fn is_profile_online(&self, target: i64, app_id: Option<i64>) -> bool;
}

/// Serves the compatibility profile response using the dispatcher-verified identity.
pub fn get_compatible_full_user(
    host: &impl FullUserHost,
    context: &RpcContext,
    params: &[u8],
    clock: impl FnOnce() -> i64,
) -> ProtocolResult<Vec<u8>> {
    let caller = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let target = decode_full_user_target(params, caller)?;
    let platform = context.platform_session().is_some();
    let scope = if platform {
        let scope = auth_session_scope_from_context(context)?;
        Some((scope.tenant_id, scope.app_id))
    } else {
        context
            .tenant_id()
            .and_then(|tenant| Uuid::parse_str(tenant).ok())
            .zip(context.app_id())
    };
    let profile = match scope {
        Some((tenant_id, app_id)) => host.read_platform_profile(tenant_id, app_id, target)?,
        None => None,
    };
    let (username, name) = match profile {
        Some(profile) => (None, profile.nickname),
        None if platform => return Err(profile_not_found()),
        None => {
            let profile = host.read_legacy_profile(target)?;
            (Some(profile.username), profile.real_name)
        }
    };
    let presence_app = scope.filter(|_| platform).map(|(_, app_id)| app_id);
    tracing::debug!(
        ?presence_app,
        platform,
        "projecting compatibility IM profile"
    );
    let user = display_user_with_presence(
        target,
        username.as_deref(),
        name.as_deref(),
        host.is_profile_online(target, presence_app),
        clock(),
    );
    Ok(encode_full_user_response(target, user))
}

/// Returns the same response for a target outside the caller's view and an absent one.
pub fn profile_not_found() -> ProtocolError {
    ProtocolError::RpcError {
        code: 404,
        message: "user not found".into(),
    }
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

/// Adds the compatibility gateway's transient presence projection to a display profile.
pub fn display_user_with_presence(
    protocol_user_id: i64,
    username: Option<&str>,
    name: Option<&str>,
    online: bool,
    timestamp: i64,
) -> User {
    let now = timestamp as i32;
    let kind = if online {
        user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
            expires: now.saturating_add(300),
        })
    } else {
        user_status::Kind::UserStatusOffline(UserStatusOfflineCtor { was_online: now })
    };
    display_user(
        protocol_user_id,
        username,
        name,
        Some(UserStatus { kind: Some(kind) }),
    )
}

/// Encodes the full-user result shared by the two gateway modes.
pub fn encode_full_user_response(protocol_user_id: i64, user: User) -> Vec<u8> {
    UsersGetFullUserResponse {
        result: Some(full_user_result(protocol_user_id, user)),
    }
    .encode_to_vec()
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
