//! Primary credential validation and the policy-gated console sign-in flow.

use std::sync::Arc;

use async_trait::async_trait;
use mp_contract::{AuthLoginRequest, AuthLoginResponse};
use mp_kernel::ids::PublicIdKind;
use mp_kernel::kms::KmsEnvelope;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::{ConsoleTotpSignIn, PgConsoleSessions},
};

use super::console::{Audience, ConsoleJwt};
use super::console_throttle::ConsoleSignInThrottle;
use super::console_totp::ConsoleTotp;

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
    totp: Option<ConsoleTotp>,
}

impl ConsoleLogin {
    /// Enables verification of KMS-wrapped console TOTP secrets.
    pub fn with_totp(mut self, kms: Arc<dyn KmsEnvelope>, key_ref: String) -> Self {
        self.totp = Some(ConsoleTotp::new(kms, key_ref));
        self
    }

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
            totp: None,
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
        let code = totp.as_deref().map(String::as_str);
        let grant = if let (true, Some(code), Some(verifier)) =
            (proof.account.mfa_enabled, code, &self.totp)
        {
            let (envelope, time) = self
                .sessions
                .load_totp_envelope(&proof)
                .await
                .map_err(JsonApiError::new)?;
            let step = verifier
                .verify(&envelope, time, code)
                .await
                .map_err(JsonApiError::new)?;
            match self
                .sessions
                .finish_totp_sign_in(proof, envelope, step)
                .await
                .map_err(JsonApiError::new)?
            {
                ConsoleTotpSignIn::Approved(grant) => grant,
                ConsoleTotpSignIn::Required(challenge) => return Err(mfa_required(challenge)),
            }
        } else {
            let mfa = if proof.account.mfa_enabled && code.is_none() {
                false
            } else {
                self.policy
                    .password_verified(audience, &login, &proof.account, code)
                    .await?
            };
            if proof.account.mfa_enabled && !mfa {
                let challenge = self
                    .sessions
                    .start_mfa_challenge(proof)
                    .await
                    .map_err(JsonApiError::new)?;
                return Err(mfa_required(challenge));
            }
            let mfa = proof.account.mfa_enabled && mfa;
            self.sessions
                .issue_from_password(proof, mfa)
                .await
                .map_err(JsonApiError::new)?
        };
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

/// Returns the public challenge response without exposing the submitted authenticator value.
fn mfa_required(challenge: Uuid) -> JsonApiError {
    JsonApiError::new(ErrorCode::MfaRequired)
        .with_details(serde_json::json!({ "challenge_id": challenge }))
}
