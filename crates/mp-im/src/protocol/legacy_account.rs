//! Legacy account RPCs backed by the compatibility host's account directory.

use im_protocol::protocol::{
    AccountCheckUsernameRequest, AccountCheckUsernameResponse, AccountDeleteAccountRequest,
    AccountDeleteAccountResponse, AccountUpdateProfileRequest, AccountUpdateProfileResponse,
    AccountUpdateUsernameRequest, AccountUpdateUsernameResponse, User,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{
    user_profile::{display_user_with_presence, profile_not_found, LegacyImUserProfile},
    user_state_mutation_pending, user_state_query_pending,
};

/// Account mapping, storage, and local presence supplied by the legacy account host.
pub trait LegacyAccountHost {
    /// Resolves a protocol user through the host's legacy account mapping.
    fn account_id(&self, protocol_user_id: i64) -> Option<i64>;

    /// Looks up the owner of a name in the legacy global namespace.
    fn username_owner(&self, username: &str) -> ProtocolResult<Option<i64>>;

    /// Reads the compatibility profile for an existing mapped account.
    fn read_profile(&self, account_id: i64) -> ProtocolResult<Option<LegacyImUserProfile>>;

    /// Stores the display name and returns the resulting profile.
    fn write_display_name(
        &self,
        account_id: i64,
        display_name: String,
    ) -> ProtocolResult<LegacyImUserProfile>;

    /// Stores a name using the native repository's uniqueness enforcement.
    fn write_username(
        &self,
        account_id: i64,
        username: &str,
    ) -> ProtocolResult<LegacyImUserProfile>;

    /// Marks the mapped legacy account as deleted.
    fn soft_delete_account(&self, account_id: i64) -> ProtocolResult<()>;

    /// Removes the deleted account's connections and local protocol mapping.
    fn clear_deleted_account(&self, account_id: i64);

    /// Returns the local presence used by legacy profile replies.
    fn is_online(&self, protocol_user_id: i64) -> bool;
}

/// Updates a legacy profile name or returns the existing projection for an empty request.
pub fn update_profile(
    host: &impl LegacyAccountHost,
    context: &RpcContext,
    params: &[u8],
    clock: impl FnOnce() -> i64,
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_mutation_pending("account.updateProfile")
    })?;
    let request = AccountUpdateProfileRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.about.is_some()
        || request.gender.is_some()
        || request.age.is_some()
        || request.region.is_some()
    {
        return Err(user_state_mutation_pending(
            "account.updateProfile metadata",
        ));
    }

    let account = resolve_account(host, caller)?;
    let existing = host.read_profile(account)?.ok_or_else(profile_not_found)?;
    let change_name = request.first_name.is_some() || request.last_name.is_some();
    let updated = if change_name {
        let display_name = [request.first_name.as_deref(), request.last_name.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if display_name.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "profile name cannot be empty".into(),
            });
        }
        host.write_display_name(account, display_name)?
    } else {
        existing
    };
    tracing::debug!(change_name, "projecting legacy profile result");
    Ok(AccountUpdateProfileResponse {
        result: Some(project_profile(host, caller, &updated, clock())),
    }
    .encode_to_vec())
}

/// Checks a legacy username while treating its current owner as eligible to retain it.
pub fn check_username(
    host: &impl LegacyAccountHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_query_pending("account.checkUsername")
    })?;
    let request = AccountCheckUsernameRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let username = validate_username(&request.username)?;
    let available = match host.username_owner(username)? {
        Some(owner) => host.account_id(caller) == Some(owner),
        None => true,
    };
    tracing::debug!(available, "checked legacy username availability");
    Ok(AccountCheckUsernameResponse { result: available }.encode_to_vec())
}

/// Updates the mapped legacy account and projects the stored profile.
pub fn update_username(
    host: &impl LegacyAccountHost,
    context: &RpcContext,
    params: &[u8],
    clock: impl FnOnce() -> i64,
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_mutation_pending("account.updateUsername")
    })?;
    let request = AccountUpdateUsernameRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let username = validate_username(&request.username)?;
    let account = resolve_account(host, caller)?;
    if host
        .username_owner(username)?
        .is_some_and(|owner| owner != account)
    {
        return Err(ProtocolError::RpcError {
            code: 409,
            message: "USERNAME_OCCUPIED".into(),
        });
    }
    let updated = host.write_username(account, username)?;
    tracing::debug!("updated legacy username");
    Ok(AccountUpdateUsernameResponse {
        result: Some(project_profile(host, caller, &updated, clock())),
    }
    .encode_to_vec())
}

/// Soft-deletes the account before removing its local connection state.
pub fn delete_account(
    host: &impl LegacyAccountHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_mutation_pending("account.deleteAccount")
    })?;
    AccountDeleteAccountRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let account = resolve_account(host, caller)?;
    host.soft_delete_account(account)?;
    host.clear_deleted_account(account);
    tracing::debug!("removed deleted legacy account connection state");
    Ok(AccountDeleteAccountResponse { result: true }.encode_to_vec())
}

/// Keeps dispatcher-verified platform participants outside the legacy account directory.
fn require_legacy_caller(
    context: &RpcContext,
    unavailable: impl FnOnce() -> ProtocolError,
) -> ProtocolResult<i64> {
    let caller = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    if context.platform_session().is_some() {
        return Err(unavailable());
    }
    Ok(caller)
}

/// Resolves the original business account or returns the legacy mapping error.
fn resolve_account(host: &impl LegacyAccountHost, protocol_user_id: i64) -> ProtocolResult<i64> {
    host.account_id(protocol_user_id)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 404,
            message: "protocol user mapping not found".into(),
        })
}

/// Trims an ASCII username and checks its existing length and character rules.
fn validate_username(username: &str) -> ProtocolResult<&str> {
    let username = username.trim();
    let mut chars = username.bytes();
    if !(5..=32).contains(&username.len())
        || !chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
    {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "USERNAME_INVALID".into(),
        });
    }
    Ok(username)
}

/// Encodes display fields with the original protocol user ID and local presence.
fn project_profile(
    host: &impl LegacyAccountHost,
    protocol_user_id: i64,
    profile: &LegacyImUserProfile,
    timestamp: i64,
) -> User {
    display_user_with_presence(
        protocol_user_id,
        Some(&profile.username),
        profile.real_name.as_deref(),
        host.is_online(protocol_user_id),
        timestamp,
    )
}
