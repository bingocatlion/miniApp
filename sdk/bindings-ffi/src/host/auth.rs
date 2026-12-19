//! Developer grants issued for the currently bound application.

use std::sync::Arc;

use mp_sdk_core::{
    app_session::AppSession,
    developer_auth::{
        Authorization as CoreAuthorization, AuthorizeResult as CoreGrant, UserInfo as CoreUserInfo,
    },
};

use super::NativeAccountError;
use crate::runtime::InstanceRuntime;

pub use mp_sdk_core::developer_auth::Prompt as AuthPrompt;

/// An immutable developer authorization code and its PKCE proof.
///
/// The native handle retains the core's zeroizing storage. Hosts copy credentials
/// only through explicit accessors for redemption by their developer server.
pub struct AuthorizeResult(CoreGrant);

impl AuthorizeResult {
    /// Copies the one-time authorization code.
    pub fn code(&self) -> String {
        self.0.code().to_owned()
    }

    /// Copies the corresponding PKCE verifier.
    pub fn code_verifier(&self) -> String {
        self.0.code_verifier().to_owned()
    }

    /// Returns the scopes the issuer granted.
    pub fn granted_scopes(&self) -> Vec<String> {
        self.0.granted_scopes.clone()
    }

    /// Returns the grant's lifetime in seconds at issuance.
    pub fn expires_in(&self) -> i64 {
        self.0.expires_in
    }
}

/// Scope-filtered UserInfo. Personal fields are available only through explicit accessors.
pub struct UserInfo(CoreUserInfo);

/// The consent receipt for the current application, with RFC 3339 timestamps.
pub struct Authorization {
    pub id: String,
    pub scopes: Vec<String>,
    pub granted_at: String,
    pub last_used_at: Option<String>,
}

impl From<CoreAuthorization> for Authorization {
    /// Converts the validated receipt to the native binding's value representation.
    fn from(value: CoreAuthorization) -> Self {
        Self {
            id: value.id.to_string(),
            scopes: value.scopes,
            granted_at: value.granted_at.to_rfc3339(),
            last_used_at: value.last_used_at.map(|at| at.to_rfc3339()),
        }
    }
}

impl UserInfo {
    /// Returns the subject scoped to this application.
    pub fn openid(&self) -> String {
        self.0.openid.clone()
    }

    /// Returns the organization-scoped identifier when granted.
    pub fn unionid(&self) -> Option<String> {
        self.0.unionid.clone()
    }

    /// Returns the authorized profile name.
    pub fn nickname(&self) -> Option<String> {
        self.0.nickname.clone()
    }

    /// Returns the authorized profile picture URL.
    pub fn avatar_url(&self) -> Option<String> {
        self.0.avatar_url.clone()
    }

    /// Returns the authorized profile locale.
    pub fn locale(&self) -> Option<String> {
        self.0.locale.clone()
    }

    /// Returns the phone number when the issuer allowed and audited its disclosure.
    pub fn phone_number(&self) -> Option<String> {
        self.0.phone_number.clone()
    }

    /// Returns the email address when the issuer allowed and audited its disclosure.
    pub fn email(&self) -> Option<String> {
        self.0.email.clone()
    }
}

/// Developer OAuth scoped to one platform application binding and launch.
pub struct AuthClient {
    app: AppSession,
    runtime: InstanceRuntime,
}

impl AuthClient {
    /// Retains the bound application and its native executor.
    pub(super) fn new(app: AppSession, runtime: InstanceRuntime) -> Self {
        Self { app, runtime }
    }

    /// Requests a code with the exact approved launch scopes and prompt behavior.
    pub async fn authorize(
        &self,
        scopes: Vec<String>,
        prompt: AuthPrompt,
    ) -> Result<Arc<AuthorizeResult>, NativeAccountError> {
        let app = self.app.clone();
        let grant = self
            .runtime
            .run_local(move || async move {
                let scopes: Vec<_> = scopes.iter().map(String::as_str).collect();
                app.authorize(&scopes, prompt).await
            })
            .await??;
        Ok(Arc::new(AuthorizeResult(grant)))
    }

    /// Requests an OpenID grant without showing a consent prompt.
    pub async fn login(&self) -> Result<Arc<AuthorizeResult>, NativeAccountError> {
        self.authorize(vec!["openid".into()], AuthPrompt::None)
            .await
    }

    /// Reads the requested UserInfo fields with the SDK-only application bearer.
    pub async fn get_user_info(
        &self,
        with_scopes: Vec<String>,
    ) -> Result<Arc<UserInfo>, NativeAccountError> {
        let app = self.app.clone();
        let claims = self
            .runtime
            .run_local(move || async move {
                let scopes: Vec<_> = with_scopes.iter().map(String::as_str).collect();
                app.get_user_info(&scopes).await
            })
            .await??;
        Ok(Arc::new(UserInfo(claims)))
    }

    /// Lists the current application's active consent receipts without exposing its bearer.
    pub async fn get_authorizations(&self) -> Result<Vec<Authorization>, NativeAccountError> {
        let app = self.app.clone();
        let receipts = self
            .runtime
            .run_local(move || async move { app.get_authorizations().await })
            .await??;
        Ok(receipts.into_iter().map(Authorization::from).collect())
    }

    /// Revokes the selected consent receipt and clears the application's local OAuth grants.
    pub async fn revoke_authorization(&self, id: String) -> Result<(), NativeAccountError> {
        let id =
            uuid::Uuid::parse_str(&id).map_err(|_| NativeAccountError::Platform { code: 1002 })?;
        let app = self.app.clone();
        self.runtime
            .run_local(move || async move { app.revoke_authorization(id).await })
            .await??;
        Ok(())
    }
}
