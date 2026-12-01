#![cfg(feature = "server")]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use im_protocol::protocol::{
    auth_logged_out, AccountSetAuthorizationTtlRequest, AccountSetAuthorizationTtlResponse,
    ApiMethodId, AuthLogOutResponse,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_im::protocol::account_session::{
    AccountSetAuthorizationTtlHandler, AuthLogoutHandler, AuthorizationTtlAuthority, SessionLogout,
    UkAuthLogoutHandler,
};
use mp_im::protocol::auth_scope::AuthSessionScope;
use prost::Message;
use uuid::Uuid;

#[derive(Default)]
struct Authority {
    actions: Mutex<Vec<Action>>,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Logout(AuthSessionScope),
    VerifyApp(i64),
    SetTtl(AuthSessionScope, i32),
}

impl SessionLogout for Authority {
    fn logout_current(&self, scope: &AuthSessionScope) -> ProtocolResult<()> {
        if scope.app_id == 99 {
            return Err(ProtocolError::RpcError {
                code: 503,
                message: "revocation store unavailable".into(),
            });
        }
        self.actions
            .lock()
            .unwrap()
            .push(Action::Logout(scope.clone()));
        Ok(())
    }
}

impl AuthorizationTtlAuthority for Authority {
    fn require_tenant_app(&self, context: &RpcContext) -> ProtocolResult<()> {
        let app_id = context.app_id().unwrap();
        self.actions.lock().unwrap().push(Action::VerifyApp(app_id));
        if app_id == 99 {
            return Err(ProtocolError::AuthenticationFailed(
                "TENANT_APP_SCOPE_MISMATCH".into(),
            ));
        }
        Ok(())
    }

    fn set_authorization_ttl(&self, scope: &AuthSessionScope, days: i32) -> ProtocolResult<()> {
        self.actions
            .lock()
            .unwrap()
            .push(Action::SetTtl(scope.clone(), days));
        Ok(())
    }
}

/// Builds the credential-bound identity that the gateway delivers to each action.
fn context(method: ApiMethodId, app_id: i64, bound_session: bool) -> RpcContext {
    RpcContext::builder()
        .connection_id("account-session".into())
        .session_id(19)
        .device_id(11)
        .user_id(Some(7))
        .app_id(Some(app_id))
        .tenant_id(Some(Uuid::from_u128(3).to_string()))
        .auth_session_id(bound_session.then(|| Uuid::from_u128(5).to_string()))
        .request_id(1)
        .method_id(method as i32)
        .build()
}

/// The two logout methods and TTL honor the same authority-bound scope and wire contracts.
#[test]
fn account_session_handlers_apply_only_verified_actions_and_preserve_replies() {
    let authority = Arc::new(Authority::default());
    let logout = AuthLogoutHandler::new(authority.clone());
    let tl_logout = UkAuthLogoutHandler::new(authority.clone());
    let ttl = AccountSetAuthorizationTtlHandler::new(authority.clone());

    for (method, handler) in [
        (ApiMethodId::ApiAuthLogout, &logout as &dyn RpcHandler),
        (ApiMethodId::ApiUkAuthLogout, &tl_logout),
        (ApiMethodId::ApiAccountSetauthorizationttl, &ttl),
    ] {
        assert_eq!(handler.method_id(), method as i32);
        assert_eq!(handler.timeout(), Duration::from_secs(5));
        assert!(matches!(
            handler.handle(&context(method, 42, false), &[0xff]),
            Err(ProtocolError::RpcError { code: 401, .. })
        ));
    }
    assert!(authority.actions.lock().unwrap().is_empty());

    let scope = AuthSessionScope {
        tenant_id: Uuid::from_u128(3),
        app_id: 42,
        user_id: 7,
        device_id: 11,
        protocol_session_id: 19,
        auth_session_id: Uuid::from_u128(5),
    };
    assert!(logout
        .handle(&context(ApiMethodId::ApiAuthLogout, 42, true), &[0xff])
        .unwrap()
        .is_empty());
    let bytes = tl_logout
        .handle(&context(ApiMethodId::ApiUkAuthLogout, 42, true), &[0xff])
        .unwrap();
    let reply = AuthLogOutResponse::decode(bytes.as_slice()).unwrap();
    assert!(matches!(
        reply.result.unwrap().kind,
        Some(auth_logged_out::Kind::AuthLoggedOut(_))
    ));
    assert!(matches!(
        logout.handle(&context(ApiMethodId::ApiAuthLogout, 99, true), &[]),
        Err(ProtocolError::RpcError { code: 503, .. })
    ));

    let ttl_method = ApiMethodId::ApiAccountSetauthorizationttl;
    assert!(matches!(
        ttl.handle(&context(ttl_method, 99, true), &[0xff]),
        Err(ProtocolError::RpcError { code: 403, message }) if message == "TENANT_APP_SCOPE_MISMATCH"
    ));
    assert!(matches!(
        ttl.handle(&context(ttl_method, 42, true), &[0xff]),
        Err(ProtocolError::DecodingError(_))
    ));
    let payload = AccountSetAuthorizationTtlRequest {
        authorization_ttl_days: 30,
    }
    .encode_to_vec();
    let bytes = ttl
        .handle(&context(ttl_method, 42, true), &payload)
        .unwrap();
    assert!(
        AccountSetAuthorizationTtlResponse::decode(bytes.as_slice())
            .unwrap()
            .result
    );
    assert_eq!(
        *authority.actions.lock().unwrap(),
        [
            Action::Logout(scope.clone()),
            Action::Logout(scope.clone()),
            Action::VerifyApp(99),
            Action::VerifyApp(42),
            Action::VerifyApp(42),
            Action::SetTtl(scope, 30),
        ]
    );
}
