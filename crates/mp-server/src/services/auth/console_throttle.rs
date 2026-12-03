//! The shared password threshold and injectable CAPTCHA verifier for console login.

use std::sync::Arc;

use async_trait::async_trait;
use hmac::{Hmac, Mac};
use mp_kernel::clock::Clock;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    errors::ErrorCode,
    repository::diesel_impl::{
        console_accounts::VerifiedConsolePassword,
        console_throttle::{verify_attempt, ConsoleAttempt, ConsoleThrottleSubject, PasswordCheck},
    },
};

use super::console::Audience;

/// Verifies a present CAPTCHA response through the deployment's configured provider.
#[async_trait]
pub trait ConsoleCaptchaVerifier: Send + Sync {
    /// Checks an unexpired proof for this login flow. Provider failures return an error.
    async fn verify(&self, response: &str) -> Result<bool, ErrorCode>;
}

/// Enforces the persistent password attempt budget with deployment-scoped subject derivation.
pub struct ConsoleSignInThrottle {
    key: Zeroizing<[u8; 32]>,
    clock: Arc<dyn Clock>,
    captcha: Arc<dyn ConsoleCaptchaVerifier>,
}

impl ConsoleSignInThrottle {
    /// Creates a throttle with the same subject key on each serving instance.
    pub fn new(
        key: [u8; 32],
        clock: Arc<dyn Clock>,
        captcha: Arc<dyn ConsoleCaptchaVerifier>,
    ) -> Self {
        Self {
            key: Zeroizing::new(key),
            clock,
            captcha,
        }
    }

    /// Verifies an admitted password and validates CAPTCHA only after the threshold is reached.
    pub(crate) async fn check_password(
        &self,
        pool: &DbPool,
        audience: Audience,
        login: String,
        host: Option<String>,
        password: Zeroizing<String>,
        captcha: Option<&str>,
    ) -> Result<VerifiedConsolePassword, ErrorCode> {
        let subject = self.subject(audience, &login);
        let attempt = Arc::new(ConsoleAttempt {
            audience,
            subject,
            login,
            host,
            password,
        });
        let mut result = self.attempt(pool, attempt.clone(), false).await?;
        if matches!(result, PasswordCheck::CaptchaRequired) {
            let response = captcha
                .filter(|proof| !proof.trim().is_empty())
                .ok_or(ErrorCode::AuthFailed)?;
            if !self.captcha.verify(response).await? {
                return Err(ErrorCode::AuthFailed);
            }
            result = self.attempt(pool, attempt, true).await?;
        }
        match result {
            PasswordCheck::Verified(proof) => Ok(proof),
            PasswordCheck::Rejected(code) => Err(code),
            PasswordCheck::CaptchaRequired => Err(ErrorCode::AuthFailed),
        }
    }

    /// Runs the serialized database attempt off the HTTP worker.
    async fn attempt(
        &self,
        pool: &DbPool,
        attempt: Arc<ConsoleAttempt>,
        captcha_verified: bool,
    ) -> Result<PasswordCheck, ErrorCode> {
        let pool = pool.clone();
        let clock = self.clock.clone();
        actix_web::web::block(move || {
            let mut conn = pool.get().map_err(|_| ErrorCode::ServiceUnavailable)?;
            verify_attempt(&mut conn, &attempt, clock.as_ref(), captcha_verified).map_err(|_| {
                tracing::warn!("console sign-in throttle unavailable");
                ErrorCode::ServiceUnavailable
            })
        })
        .await
        .map_err(|_| ErrorCode::ServiceUnavailable)?
    }

    /// Derives the audience and username subject without storing the username itself.
    fn subject(&self, audience: Audience, login: &str) -> ConsoleThrottleSubject {
        let mut hmac =
            Hmac::<Sha256>::new_from_slice(self.key.as_slice()).expect("valid subject key");
        hmac.update(b"console-sign-in:v1\0");
        hmac.update(audience.as_str().as_bytes());
        hmac.update(b"\0");
        hmac.update(login.as_bytes());
        ConsoleThrottleSubject(format!(
            "console:{}:{}",
            audience.as_str(),
            hex::encode(hmac.finalize().into_bytes())
        ))
    }
}
