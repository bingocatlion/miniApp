//! Composition root for the console HTTP authentication stack.

use std::{io, sync::Arc, time::Duration};

use actix_web::web;
use async_trait::async_trait;
use mp_infra::cache::CacheClient;
use mp_kernel::kms::KmsEnvelope;
use reqwest::{header, redirect, Client, Url};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{
    config::AppConfig,
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::{
        console_navigation::PgConsoleNavigation, console_sessions::PgConsoleSessions,
    },
    services::auth::{
        console::{Audience, ConsoleJwt},
        console_login::{ConsoleLogin, ConsoleLoginAccount, ConsoleLoginPolicy},
        console_mfa_enrollment::ConsoleMfaEnrollment,
        console_throttle::{ConsoleCaptchaVerifier, ConsoleSignInThrottle},
    },
    surfaces::{
        console::{ConsoleTokenVerifier, JwtConsoleTokens},
        console_login::mount_login,
    },
    worker::SystemClock,
};

/// Shares the signing keys and the session directory across every console worker.
#[derive(Clone)]
pub(crate) struct ConsoleRuntime {
    pub(crate) verifier: Arc<dyn ConsoleTokenVerifier>,
    login: Arc<ConsoleLogin>,
    sessions: web::Data<PgConsoleSessions>,
    navigation: web::Data<PgConsoleNavigation>,
    enrollment: web::Data<ConsoleMfaEnrollment>,
}

impl ConsoleRuntime {
    /// Configures an opted-in console before binding the HTTP listener.
    pub(crate) fn from_config(
        config: &AppConfig,
        pool: Option<DbPool>,
        cache: Option<CacheClient>,
        kms: Option<Arc<dyn KmsEnvelope>>,
        run_mode: &str,
    ) -> io::Result<Option<Self>> {
        let clock = Arc::new(SystemClock);
        let Some(jwt) = ConsoleJwt::from_config(&config.jwt.console, clock.clone())
            .map_err(|_| invalid("console signing keys are invalid"))?
        else {
            return Ok(None);
        };

        let pool = pool.ok_or_else(|| invalid("console authentication requires PostgreSQL"))?;
        let cache =
            cache.ok_or_else(|| invalid("console authentication requires CACHE_BACKEND=redis"))?;
        let kms = kms.ok_or_else(|| invalid("console authentication requires a KMS provider"))?;
        let wrap_ref = config
            .kms
            .console_mfa_wrap_ref
            .as_ref()
            .filter(|reference| !reference.trim().is_empty())
            .ok_or_else(|| invalid("KMS_CONSOLE_MFA_WRAP_REF must be configured"))?;
        let subject_key = config
            .console_auth
            .throttle_key
            .as_ref()
            .map(|key| key.expose())
            .filter(|key| key.len() >= 32 && !key.trim().is_empty())
            .ok_or_else(|| invalid("CONSOLE_THROTTLE_KEY must contain at least 32 bytes"))?;
        let captcha = Arc::new(HttpCaptchaVerifier::from_config(config, run_mode)?);
        let console_key = Sha256::digest(subject_key.as_bytes()).into();
        let throttle = Arc::new(ConsoleSignInThrottle::new(
            console_key,
            clock.clone(),
            captcha,
        ));
        let sessions = PgConsoleSessions::new(pool.clone(), clock)
            .with_revocation_cache(cache.clone())
            .with_login_analytics_key(console_key);
        let navigation = web::Data::new(PgConsoleNavigation::new(pool.clone()));
        let jwt = Arc::new(jwt);
        let verifier = Arc::new(JwtConsoleTokens::new(
            jwt.clone(),
            Arc::new(sessions.clone()),
        ));
        let login = ConsoleLogin::new(
            pool,
            sessions.clone(),
            jwt.clone(),
            throttle,
            Arc::new(KmsLoginPolicy),
        )
        .with_totp(kms.clone(), wrap_ref.clone())
        .with_step_up_cache(cache.clone());
        let enrollment =
            ConsoleMfaEnrollment::new(sessions.clone(), cache, kms, wrap_ref.clone(), jwt);
        tracing::debug!("configured PostgreSQL console sessions, Redis and KMS-backed MFA");
        Ok(Some(Self {
            verifier,
            login: Arc::new(login),
            sessions: web::Data::new(sessions),
            navigation,
            enrollment: web::Data::new(enrollment),
        }))
    }

    /// Adds the unauthenticated login, refresh and challenge resources ahead of console scopes.
    pub(crate) fn configure(&self, cfg: &mut web::ServiceConfig) {
        cfg.app_data(self.sessions.clone())
            .app_data(self.navigation.clone())
            .app_data(self.enrollment.clone());
        mount_login(cfg, self.login.clone());
    }
}

/// The mandatory password checks run in the throttle, and MFA is only approved by KMS verification.
struct KmsLoginPolicy;

#[async_trait]
impl ConsoleLoginPolicy for KmsLoginPolicy {
    async fn before_password(
        &self,
        _: Audience,
        _: &str,
        _: Option<&str>,
    ) -> Result<(), JsonApiError> {
        Ok(())
    }

    async fn password_verified(
        &self,
        _: Audience,
        _: &str,
        _: &ConsoleLoginAccount,
        _: Option<&str>,
    ) -> Result<bool, JsonApiError> {
        Ok(false)
    }
}

/// Bounded, authenticated client for the deployment's CAPTCHA verification gateway.
struct HttpCaptchaVerifier {
    client: Client,
    endpoint: Url,
    authorization: header::HeaderValue,
}

impl HttpCaptchaVerifier {
    /// Requires TLS outside loopback development and never follows redirects carrying proofs.
    fn from_config(config: &AppConfig, run_mode: &str) -> io::Result<Self> {
        let endpoint = config
            .console_auth
            .captcha_verify_url
            .as_deref()
            .and_then(|url| Url::parse(url).ok())
            .filter(|url| {
                url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
            })
            .filter(|url| {
                url.scheme() == "https"
                    || (run_mode == "development"
                        && url.scheme() == "http"
                        && matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
            })
            .ok_or_else(|| {
                invalid("CONSOLE_CAPTCHA_VERIFY_URL must use HTTPS or development loopback HTTP")
            })?;
        let bearer = config
            .console_auth
            .captcha_verify_bearer
            .as_ref()
            .map(|value| value.expose())
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| invalid("CONSOLE_CAPTCHA_VERIFY_BEARER must be configured"))?;
        let mut authorization = header::HeaderValue::from_str(&format!("Bearer {bearer}"))
            .map_err(|_| invalid("CONSOLE_CAPTCHA_VERIFY_BEARER is invalid"))?;
        authorization.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| io::Error::other("console CAPTCHA client initialization failed"))?;
        Ok(Self {
            client,
            endpoint,
            authorization,
        })
    }
}

#[async_trait]
impl ConsoleCaptchaVerifier for HttpCaptchaVerifier {
    /// Forwards a bounded proof and accepts only an explicit successful response.
    async fn verify(&self, proof: &str) -> Result<bool, ErrorCode> {
        #[derive(Deserialize)]
        struct Verification {
            success: bool,
        }

        const MAX_BYTES: usize = 8 * 1024;
        if proof.len() > MAX_BYTES {
            return Ok(false);
        }
        let unavailable = |_| ErrorCode::ServiceUnavailable;
        let mut response = self
            .client
            .post(self.endpoint.clone())
            .header(header::AUTHORIZATION, self.authorization.clone())
            .json(&serde_json::json!({ "response": proof }))
            .send()
            .await
            .map_err(unavailable)?;
        if !response.status().is_success() {
            return Err(ErrorCode::ServiceUnavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
            if chunk.len() > MAX_BYTES - bytes.len() {
                return Err(ErrorCode::ServiceUnavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice::<Verification>(&bytes)
            .map(|reply| reply.success)
            .map_err(|_| ErrorCode::ServiceUnavailable)
    }
}

/// Emits actionable startup failures without including configuration values.
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
