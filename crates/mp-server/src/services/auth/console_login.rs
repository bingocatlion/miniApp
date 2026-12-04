//! Primary credential validation and the policy-gated console sign-in flow.

use std::sync::Arc;

use async_trait::async_trait;
use mp_contract::{AuthLoginRequest, AuthLoginResponse};
#[cfg(feature = "redis-cache")]
use mp_infra::cache::CacheClient;
use mp_kernel::ids::PublicIdKind;
use mp_kernel::kms::KmsEnvelope;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::{
        ConsoleLoginFactor, ConsoleMfaSignIn, ConsoleRefreshGrant, PgConsoleSessions,
    },
    security::password::verify_argon2id,
};

use super::console::{Audience, ConsoleJwt};
#[cfg(feature = "redis-cache")]
use super::console_mfa_enrollment::publish_sign_in_totp;
use super::console_throttle::ConsoleSignInThrottle;
use super::console_totp::ConsoleTotp;

pub use crate::repository::diesel_impl::console_accounts::ConsoleLoginAccount;

/// Input factor for a second request after successful primary authentication.
pub(crate) enum LoginMfaCode {
    Totp(Zeroizing<String>),
    Recovery(Zeroizing<String>),
}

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
    #[cfg(feature = "redis-cache")]
    step_up_cache: Option<CacheClient>,
}

impl ConsoleLogin {
    /// Enables verification of KMS-wrapped console TOTP secrets.
    pub fn with_totp(mut self, kms: Arc<dyn KmsEnvelope>, key_ref: String) -> Self {
        self.totp = Some(ConsoleTotp::new(kms, key_ref));
        self
    }

    /// Enables publication of recent TOTP proofs for committed login sessions.
    #[cfg(feature = "redis-cache")]
    pub fn with_step_up_cache(mut self, cache: CacheClient) -> Self {
        self.step_up_cache = Some(cache);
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
            #[cfg(feature = "redis-cache")]
            step_up_cache: None,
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
        if let (true, Some(code), Some(verifier)) = (proof.account.mfa_enabled, code, &self.totp) {
            let (envelope, time) = self
                .sessions
                .load_totp_envelope(&proof)
                .await
                .map_err(JsonApiError::new)?;
            let step = verifier
                .verify(&envelope, time, code)
                .await
                .map_err(JsonApiError::new)?;
            let result = self
                .sessions
                .finish_totp_sign_in(proof, envelope, step)
                .await
                .map_err(JsonApiError::new)?;
            return self.finish_mfa_response(audience, result).await;
        }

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
        let grant = self
            .sessions
            .issue_from_password(proof, mfa)
            .await
            .map_err(JsonApiError::new)?;
        self.login_response(audience, grant)
    }

    /// Rotates an opaque credential using the route's audience and signs the new access token.
    pub(crate) async fn refresh(
        &self,
        audience: Audience,
        credential: Zeroizing<String>,
    ) -> Result<AuthLoginResponse, JsonApiError> {
        let grant = self
            .sessions
            .rotate(audience, credential.as_str())
            .await
            .map_err(JsonApiError::new)?;
        self.login_response(audience, grant)
    }

    /// Exchanges a primary challenge and a verified second factor for console credentials.
    pub(crate) async fn verify_challenge(
        &self,
        audience: Audience,
        host: Option<String>,
        challenge: Uuid,
        code: LoginMfaCode,
    ) -> Result<AuthLoginResponse, JsonApiError> {
        let verifier = self
            .totp
            .as_ref()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let mut pending = self
            .sessions
            .load_mfa_login_challenge(audience, host, challenge)
            .await
            .map_err(JsonApiError::new)?;
        let verified = match code {
            LoginMfaCode::Totp(code) => {
                let envelope = pending
                    .envelope
                    .as_deref()
                    .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
                let step = verifier
                    .verify(envelope, pending.unix_seconds, code.as_str())
                    .await
                    .map_err(JsonApiError::new)?;
                ConsoleLoginFactor::Totp(step)
            }
            LoginMfaCode::Recovery(code) => {
                let hashes = std::mem::take(&mut pending.recovery_hashes);
                let hash =
                    actix_web::web::block(move || match_recovery_code(code.as_str(), hashes))
                        .await
                        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
                ConsoleLoginFactor::Recovery(hash)
            }
        };
        let result = self
            .sessions
            .finish_mfa_login_challenge(pending, verified)
            .await
            .map_err(JsonApiError::new)?;
        self.finish_mfa_response(audience, result).await
    }

    /// Publishes proof only for a committed TOTP factor and returns the normal login response.
    async fn finish_mfa_response(
        &self,
        audience: Audience,
        result: ConsoleMfaSignIn,
    ) -> Result<AuthLoginResponse, JsonApiError> {
        let (grant, totp_verified_at) = match result {
            ConsoleMfaSignIn::Approved {
                grant,
                totp_verified_at,
            } => (grant, totp_verified_at),
            ConsoleMfaSignIn::Required(challenge) => return Err(mfa_required(challenge)),
        };
        #[cfg(feature = "redis-cache")]
        if let (Some(cache), Some(verified_at)) = (&self.step_up_cache, totp_verified_at) {
            publish_sign_in_totp(cache, audience, grant.identity, verified_at).await;
        }
        #[cfg(not(feature = "redis-cache"))]
        let _ = totp_verified_at;
        self.login_response(audience, grant)
    }

    /// Signs an access token for a committed session and returns the initial refresh credential.
    fn login_response(
        &self,
        audience: Audience,
        grant: ConsoleRefreshGrant,
    ) -> Result<AuthLoginResponse, JsonApiError> {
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

/// Verifies the issued Base32 recovery code against its stored Argon2id hash.
fn match_recovery_code(code: &str, hashes: Vec<String>) -> Option<String> {
    if code.len() != 26
        || !code
            .bytes()
            .all(|byte| matches!(byte, b'A'..=b'Z' | b'2'..=b'7'))
    {
        return None;
    }
    hashes
        .into_iter()
        .find(|hash| verify_argon2id(code, Some(hash)))
}

/// Returns the public challenge response without exposing the submitted authenticator value.
fn mfa_required(challenge: Uuid) -> JsonApiError {
    JsonApiError::new(ErrorCode::MfaRequired)
        .with_details(serde_json::json!({ "challenge_id": challenge }))
}
