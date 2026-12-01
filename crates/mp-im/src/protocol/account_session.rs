//! Shared Wire2 account-session mutation handlers.

use std::{sync::Arc, time::Duration};

use im_protocol::protocol::{
    auth_logged_out, AccountSetAuthorizationTtlRequest, AccountSetAuthorizationTtlResponse,
    ApiMethodId, AuthLogOutResponse, AuthLoggedOut, AuthLoggedOutCtor,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::auth_scope::{auth_session_scope_from_context, AuthSessionScope};

/// Revokes an authenticated authorization session through the host's durable coordinator.
pub trait SessionLogout: Send + Sync {
    /// Persists the revocation and the host's associated side effects.
    fn logout_current(&self, scope: &AuthSessionScope) -> ProtocolResult<()>;
}

/// Provides platform mapping and durable account authorization policy.
pub trait AuthorizationTtlAuthority: Send + Sync {
    /// Requires the verified tenant to own the negotiated application.
    fn require_tenant_app(&self, context: &RpcContext) -> ProtocolResult<()>;

    /// Applies a new authorization lifetime for the authenticated actor.
    fn set_authorization_ttl(&self, scope: &AuthSessionScope, days: i32) -> ProtocolResult<()>;
}

/// Handles the standard empty-reply session logout.
pub struct AuthLogoutHandler {
    authority: Arc<dyn SessionLogout>,
}

impl AuthLogoutHandler {
    /// Connects logout to the host's session authority.
    pub fn new(authority: Arc<dyn SessionLogout>) -> Self {
        Self { authority }
    }
}

impl RpcHandler for AuthLogoutHandler {
    /// Revokes the verified session, then returns the compatibility reply.
    fn handle(&self, context: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        let scope = auth_session_scope_from_context(context)?;
        self.authority.logout_current(&scope)?;
        Ok(Vec::new())
    }
    /// Returns the standard logout method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthLogout as i32
    }
    /// Retains the gateway deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Handles the TL compatibility session logout.
pub struct UkAuthLogoutHandler {
    authority: Arc<dyn SessionLogout>,
}

impl UkAuthLogoutHandler {
    /// Connects TL logout to the host's session authority.
    pub fn new(authority: Arc<dyn SessionLogout>) -> Self {
        Self { authority }
    }
}

impl RpcHandler for UkAuthLogoutHandler {
    /// Revokes the verified session, then returns the TL constructor.
    fn handle(&self, context: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        let scope = auth_session_scope_from_context(context)?;
        self.authority.logout_current(&scope)?;
        Ok(AuthLogOutResponse {
            result: Some(AuthLoggedOut {
                kind: Some(auth_logged_out::Kind::AuthLoggedOut(
                    AuthLoggedOutCtor::default(),
                )),
            }),
        }
        .encode_to_vec())
    }
    /// Returns the TL compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUkAuthLogout as i32
    }
    /// Retains the gateway deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Handles authorization lifetime changes for the verified session's account.
pub struct AccountSetAuthorizationTtlHandler {
    authority: Arc<dyn AuthorizationTtlAuthority>,
}

impl AccountSetAuthorizationTtlHandler {
    /// Connects policy writes and tenant verification to the host.
    pub fn new(authority: Arc<dyn AuthorizationTtlAuthority>) -> Self {
        Self { authority }
    }
}

impl RpcHandler for AccountSetAuthorizationTtlHandler {
    /// Checks the actor's scope and applies the requested policy.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let scope = auth_session_scope_from_context(context)?;
        self.authority
            .require_tenant_app(context)
            .map_err(|error| match error {
                ProtocolError::AuthenticationFailed(message)
                    if message == "TENANT_APP_SCOPE_MISMATCH" =>
                {
                    ProtocolError::RpcError { code: 403, message }
                }
                error => error,
            })?;
        let request = AccountSetAuthorizationTtlRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        self.authority
            .set_authorization_ttl(&scope, request.authorization_ttl_days)?;
        Ok(AccountSetAuthorizationTtlResponse { result: true }.encode_to_vec())
    }
    /// Returns the account authorization lifetime method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSetauthorizationttl as i32
    }
    /// Retains the gateway deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
