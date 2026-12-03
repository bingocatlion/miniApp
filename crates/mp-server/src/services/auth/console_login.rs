//! Primary credential validation and the policy-gated console sign-in flow.

use std::sync::Arc;

use async_trait::async_trait;
use mp_contract::{AuthLoginRequest, AuthLoginResponse};
use mp_kernel::ids::PublicIdKind;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::{
        console_accounts::verify_primary, console_sessions::PgConsoleSessions,
    },
};

use super::console::{Audience, ConsoleJwt};

pub use crate::repository::diesel_impl::console_accounts::ConsoleLoginAccount;

/// Supplies request throttling and MFA before a console session can be issued.
#[async_trait]
pub trait ConsoleLoginPolicy: Send + Sync {
    /// Checks the attempt budget and any required CAPTCHA before password verification.
    async fn before_password(
        &self,
        audience: Audience,
        login: &str,
        captcha: Option<&str>,
    ) -> Result<(), JsonApiError>;

    /// Records an unsuccessful primary credential attempt.
    async fn password_rejected(&self, audience: Audience, login: &str) -> Result<(), JsonApiError>;

    /// Applies MFA requirements and returns the MFA state for a session allowed by the policy.
    async fn password_verified(
        &self,
        audience: Audience,
        login: &str,
        account: &ConsoleLoginAccount,
        totp: Option<&str>,
    ) -> Result<bool, JsonApiError>;
}

/// Composes console credentials, policy, and issuance without a default policy.
pub struct ConsoleLogin {
    pool: DbPool,
    sessions: PgConsoleSessions,
    jwt: Arc<ConsoleJwt>,
    policy: Arc<dyn ConsoleLoginPolicy>,
}

impl ConsoleLogin {
    /// Builds the console login service.
    pub fn new(
        pool: DbPool,
        sessions: PgConsoleSessions,
        jwt: Arc<ConsoleJwt>,
        policy: Arc<dyn ConsoleLoginPolicy>,
    ) -> Self {
        Self {
            pool,
            sessions,
            jwt,
            policy,
        }
    }

    /// Authenticates an account for the selected console, then issues a policy-approved session.
    pub(crate) async fn sign_in(
        &self,
        audience: Audience,
        host: Option<String>,
        request: AuthLoginRequest,
    ) -> Result<AuthLoginResponse, JsonApiError> {
        let AuthLoginRequest {
            username,
            password,
            captcha,
            totp,
        } = request;
        let password = Zeroizing::new(password);
        let totp = totp.map(Zeroizing::new);
        let login = if audience == Audience::Dev {
            username.trim().to_lowercase()
        } else {
            username.trim().to_owned()
        };
        self.policy
            .before_password(audience, &login, captcha.as_deref())
            .await?;
        let proof = match verify_primary(&self.pool, audience, login.clone(), host, password).await
        {
            Ok(proof) => proof,
            Err(code) => {
                if code == ErrorCode::AuthFailed {
                    self.policy.password_rejected(audience, &login).await?;
                }
                return Err(JsonApiError::new(code));
            }
        };
        let mfa = self
            .policy
            .password_verified(
                audience,
                &login,
                &proof.account,
                totp.as_deref().map(String::as_str),
            )
            .await?;
        let grant = self
            .sessions
            .issue_from_password(proof, mfa)
            .await
            .map_err(JsonApiError::new)?;
        let access_token = self
            .jwt
            .issue_access(audience, &grant.identity)
            .map_err(JsonApiError::new)?;
        Ok(AuthLoginResponse {
            access_token,
            refresh_token: grant.refresh.expose().into(),
            expires_in: audience.access_ttl_seconds(),
            user: PublicIdKind::EndUser.encode(grant.identity.public_id.as_u128()),
        })
    }
}
