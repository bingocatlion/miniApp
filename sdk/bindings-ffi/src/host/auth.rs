//! Developer grants issued for the currently bound application.

use std::sync::Arc;

use mp_sdk_core::{app_session::AppSession, developer_auth::AuthorizeResult as CoreGrant};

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
}
