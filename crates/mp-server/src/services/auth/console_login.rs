//! Primary credential validation and the policy-gated console sign-in flow.

use std::sync::Arc;

use async_trait::async_trait;
use mp_contract::{AuthLoginRequest, AuthLoginResponse};
use mp_kernel::ids::PublicIdKind;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::PgConsoleSessions,
};

use super::console::{Audience, ConsoleJwt};
use super::console_throttle::ConsoleSignInThrottle;

pub use crate::repository::diesel_impl::console_accounts::ConsoleLoginAccount;

/// Supplies deployment-specific policy before a console session can be issued.
#[async_trait]
pub trait ConsoleLoginPolicy: Send + Sync {
    /// Checks any additional policy before the mandatory password throttle.
    async fn before_password(
        &self,
        audience: Audience,
        login: &str,
        captcha: Option<&str>,
    ) -> Result<(), JsonApiError>;

    /// Validates any supplied second factor and confirms the MFA state for an approved session.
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
    throttle: Arc<ConsoleSignInThrottle>,
    policy: Arc<dyn ConsoleLoginPolicy>,
}

impl ConsoleLogin {
    /// Builds the console login service.
    pub fn new(
        pool: DbPool,
        sessions: PgConsoleSessions,
        jwt: Arc<ConsoleJwt>,
        throttle: Arc<ConsoleSignInThrottle>,
        policy: Arc<dyn ConsoleLoginPolicy>,
    ) -> Self {
        Self {
            pool,
            sessions,
            jwt,
            throttle,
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
        let proof = self
            .throttle
            .check_password(
                &self.pool,
                audience,
                login.clone(),
                host,
                password,
                captcha.as_deref(),
            )
            .await
            .map_err(JsonApiError::new)?;
        let mfa = if proof.account.mfa_enabled && totp.is_none() {
            false
        } else {
            self.policy
                .password_verified(
                    audience,
                    &login,
                    &proof.account,
                    totp.as_deref().map(String::as_str),
                )
                .await?
        };
        if proof.account.mfa_enabled && !mfa {
            let challenge_id = self
                .sessions
                .start_mfa_challenge(proof)
                .await
                .map_err(JsonApiError::new)?;
            return Err(JsonApiError::new(ErrorCode::MfaRequired)
                .with_details(serde_json::json!({ "challenge_id": challenge_id })));
        }
        let mfa = proof.account.mfa_enabled && mfa;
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
