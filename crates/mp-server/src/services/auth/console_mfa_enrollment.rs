//! Prepares a console authenticator and stores only its sealed pending state.

use std::{sync::Arc, time::Duration};

use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use data_encoding::BASE32_NOPAD;
use mp_infra::cache::CacheClient;
use mp_kernel::kms::KmsEnvelope;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    security::password::verify_argon2id,
};

use super::{
    console::{Audience, ConsoleIdentity, ConsoleJwt, PendingConsoleEnrollment},
    console_totp::{ConsoleTotp, SECRET_BYTES},
};

const ENROLL_TTL: u64 = 600;
const CACHE_TIMEOUT: Duration = Duration::from_millis(500);
const RECOVERY_CODES: usize = 10;
const STEP_UP_TTL_SECONDS: u64 = 300;

/// Redis proof tied to a single verified TOTP session.
#[derive(Deserialize, Serialize)]
struct StepUpProof {
    audience: Audience,
    tenant_id: Uuid,
    user_id: i64,
    session_id: Uuid,
    verified_at: i64,
}

impl StepUpProof {
    /// Checks session and account binding even if a cache value is copied to another key.
    fn matches(&self, audience: Audience, identity: ConsoleIdentity) -> bool {
        self.audience == audience
            && self.tenant_id == identity.tenant_id
            && self.user_id == identity.user_id
            && self.session_id == identity.session_id
    }
}

/// Prepares authenticator enrollment for a verified console session.
pub struct ConsoleMfaEnrollment {
    sessions: PgConsoleSessions,
    cache: CacheClient,
    totp: ConsoleTotp,
    jwt: Arc<ConsoleJwt>,
}

/// Setup details delivered only in the enrollment response.
#[derive(Serialize)]
pub(crate) struct EnrollmentSetup {
    challenge_id: Uuid,
    otpauth_uri: String,
    recovery_codes: Vec<String>,
    expires_in: u64,
}

/// Credentials for the existing session after its MFA state changes.
#[derive(Serialize)]
pub(crate) struct MfaSessionUpdate {
    access_token: String,
    expires_in: i64,
}

impl ConsoleMfaEnrollment {
    /// Requires a fresh TOTP confirmation before entering a sensitive write transaction.
    pub async fn require_recent(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
    ) -> Result<(), JsonApiError> {
        identity.validate(audience).map_err(JsonApiError::new)?;
        let key = step_up_key(identity.session_id);
        let raw: Option<Vec<u8>> = tokio::time::timeout(CACHE_TIMEOUT, async {
            self.cache.connect().await?.get(&key).await
        })
        .await
        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?
        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let verified_at = raw
            .as_deref()
            .and_then(|raw| serde_json::from_slice::<StepUpProof>(raw).ok())
            .filter(|proof| proof.matches(audience, identity))
            .map(|proof| proof.verified_at);
        let challenge = self
            .sessions
            .check_step_up(audience, identity, verified_at, STEP_UP_TTL_SECONDS as i64)
            .await
            .map_err(JsonApiError::new)?;
        if let Some(challenge) = challenge {
            tracing::debug!(tenant_id=%identity.tenant_id, user_id=identity.user_id, "console step-up required");
            return Err(JsonApiError::new(ErrorCode::MfaRequired)
                .with_details(serde_json::json!({"challenge_id": challenge})));
        }
        Ok(())
    }

    /// Completes enrollment or confirms a sensitive operation for the existing authenticated session.
    pub(crate) async fn verify(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        challenge_id: Uuid,
        code: &str,
    ) -> Result<MfaSessionUpdate, ErrorCode> {
        if !identity.mfa {
            return self.confirm(audience, identity, challenge_id, code).await;
        }
        let (envelope, time) = self
            .sessions
            .prepare_step_up(audience, identity, challenge_id)
            .await?;
        let step = self.totp.verify(&envelope, time, code).await?;
        let verified_at = self
            .sessions
            .finish_step_up(audience, identity, challenge_id, envelope, step)
            .await?
            .ok_or(ErrorCode::MfaRequired)?;
        store_step_up(&self.cache, audience, identity, verified_at).await?;
        tracing::debug!(tenant_id=%identity.tenant_id, user_id=identity.user_id, "console step-up verified");
        self.updated_session(audience, identity)
    }

    /// Configures the session authority, ephemeral store and KMS enrollment key.
    pub fn new(
        sessions: PgConsoleSessions,
        cache: CacheClient,
        kms: Arc<dyn KmsEnvelope>,
        key_ref: String,
        jwt: Arc<ConsoleJwt>,
    ) -> Self {
        Self {
            sessions,
            cache,
            totp: ConsoleTotp::new(kms, key_ref),
            jwt,
        }
    }

    /// Starts a ten-minute setup window, replacing an earlier setup on the same session.
    pub(crate) async fn begin(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
    ) -> Result<EnrollmentSetup, ErrorCode> {
        let username = self
            .sessions
            .mfa_enrollment_subject(audience, identity)
            .await?;
        let mut seed = Zeroizing::new([0u8; SECRET_BYTES]);
        OsRng
            .try_fill_bytes(seed.as_mut())
            .map_err(|_| ErrorCode::ServiceUnavailable)?;
        let secret_enc = self.totp.seal(seed.as_ref()).await?;
        let RecoveryCodes { codes, hashes } = actix_web::web::block(generate_recovery_codes)
            .await
            .map_err(|_| ErrorCode::ServiceUnavailable)??;
        let challenge_id = Uuid::new_v4();
        let pending = PendingConsoleEnrollment {
            challenge_id,
            secret_enc,
            recovery_hashes: hashes,
            expires_at: self.sessions.mfa_now() + chrono::TimeDelta::seconds(ENROLL_TTL as i64),
        };
        let pending = serde_json::to_vec(&pending).map_err(|_| ErrorCode::General)?;
        let key = enrollment_key(identity);
        tokio::time::timeout(CACHE_TIMEOUT, async {
            self.cache
                .connect()
                .await?
                .set(&key, &pending, Some(ENROLL_TTL))
                .await
        })
        .await
        .map_err(|_| ErrorCode::ServiceUnavailable)?
        .map_err(|_| ErrorCode::ServiceUnavailable)?;
        self.sessions
            .audit_mfa_enrollment(audience, identity)
            .await?;
        let label = utf8_percent_encode(&username, NON_ALPHANUMERIC);
        let secret = Zeroizing::new(BASE32_NOPAD.encode(seed.as_ref()));
        Ok(EnrollmentSetup {
            challenge_id,
            otpauth_uri: format!(
                "otpauth://totp/Owl:{label}?issuer=Owl&secret={}",
                secret.as_str()
            ),
            recovery_codes: codes,
            expires_in: ENROLL_TTL,
        })
    }

    /// Confirms a pending authenticator for the originating session and returns its upgraded token.
    pub(crate) async fn confirm(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        challenge_id: Uuid,
        code: &str,
    ) -> Result<MfaSessionUpdate, ErrorCode> {
        let key = enrollment_key(identity);
        let raw: Option<Vec<u8>> = tokio::time::timeout(CACHE_TIMEOUT, async {
            self.cache.connect().await?.get(&key).await
        })
        .await
        .map_err(|_| ErrorCode::ServiceUnavailable)?
        .map_err(|_| ErrorCode::ServiceUnavailable)?;
        let raw = raw.ok_or(ErrorCode::MfaRequired)?;
        let now = self.sessions.mfa_now();
        let pending: PendingConsoleEnrollment = serde_json::from_slice(&raw)
            .ok()
            .filter(|pending: &PendingConsoleEnrollment| {
                pending.challenge_id == challenge_id && pending.expires_at > now
            })
            .ok_or(ErrorCode::MfaRequired)?;
        let step = self
            .totp
            .verify(&pending.secret_enc, now.timestamp(), code)
            .await?;
        let (identity, verified_at) = self
            .sessions
            .confirm_mfa_enrollment(audience, identity, pending, step)
            .await?
            .ok_or(ErrorCode::MfaRequired)?;
        let cleanup = tokio::time::timeout(CACHE_TIMEOUT, async {
            self.cache
                .connect()
                .await?
                .delete_if_value(&key, &raw)
                .await
        })
        .await;
        if !matches!(cleanup, Ok(Ok(_))) {
            tracing::warn!("pending console MFA enrollment will expire after activation");
        }
        publish_sign_in_totp(&self.cache, audience, identity, verified_at).await;
        self.updated_session(audience, identity)
    }

    /// Disables MFA after verifying the current password and an unused authenticator step.
    pub(crate) async fn disable(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        password: Zeroizing<String>,
        code: &str,
    ) -> Result<MfaSessionUpdate, ErrorCode> {
        let proof = self
            .sessions
            .prepare_mfa_disable(audience, identity)
            .await?;
        let (proof, password_ok) = actix_web::web::block(move || {
            let password_ok =
                verify_argon2id(password.as_str(), Some(proof.password_hash.as_str()));
            (proof, password_ok)
        })
        .await
        .map_err(|_| ErrorCode::ServiceUnavailable)?;
        let step = if password_ok {
            self.totp
                .verify(&proof.envelope, self.sessions.mfa_now().timestamp(), code)
                .await?
        } else {
            None
        };
        let rejection = if password_ok {
            ErrorCode::MfaRequired
        } else {
            ErrorCode::AuthFailed
        };
        let update = self
            .sessions
            .finish_mfa_disable(audience, identity, proof, step, rejection)
            .await?;
        let identity = update.ok_or(rejection)?;
        tracing::debug!(tenant_id = %identity.tenant_id, user_id = identity.user_id, "console MFA disabled");
        self.updated_session(audience, identity)
    }

    /// Signs an access token reflecting the committed MFA state.
    fn updated_session(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
    ) -> Result<MfaSessionUpdate, ErrorCode> {
        Ok(MfaSessionUpdate {
            access_token: self.jwt.issue_access(audience, &identity)?,
            expires_in: audience.access_ttl_seconds(),
        })
    }
}

/// Publishes proof for a committed login or enrollment without withholding the session on cache failure.
pub(super) async fn publish_sign_in_totp(
    cache: &CacheClient,
    audience: Audience,
    identity: ConsoleIdentity,
    verified_at: i64,
) {
    if let Err(code) = store_step_up(cache, audience, identity, verified_at).await {
        tracing::warn!(
            surface = audience.as_str(),
            error_code = code.code(),
            "console TOTP proof unavailable after authentication"
        );
    }
}

/// Writes the same short-lived, session-bound proof for each successful TOTP flow.
async fn store_step_up(
    cache: &CacheClient,
    audience: Audience,
    identity: ConsoleIdentity,
    verified_at: i64,
) -> Result<(), ErrorCode> {
    let proof = StepUpProof {
        audience,
        tenant_id: identity.tenant_id,
        user_id: identity.user_id,
        session_id: identity.session_id,
        verified_at,
    };
    let encoded = serde_json::to_vec(&proof).map_err(|_| ErrorCode::General)?;
    let key = step_up_key(identity.session_id);
    tokio::time::timeout(CACHE_TIMEOUT, async {
        cache
            .connect()
            .await?
            .set(&key, &encoded, Some(STEP_UP_TTL_SECONDS))
            .await
    })
    .await
    .map_err(|_| ErrorCode::ServiceUnavailable)?
    .map_err(|_| ErrorCode::ServiceUnavailable)
}

/// Uses the stable session identifier as the cache address of a recent TOTP proof.
fn step_up_key(session: Uuid) -> String {
    format!("mp:stepup:{session}")
}

/// Names enrollment state in the currently authenticated account and session.
fn enrollment_key(identity: ConsoleIdentity) -> String {
    format!(
        "mp:mfa:enroll:{}:{}:{}",
        identity.user_id, identity.tenant_id, identity.session_id
    )
}

struct RecoveryCodes {
    codes: Vec<String>,
    hashes: Vec<String>,
}

/// Generates independent 128-bit recovery codes with independent Argon2id salts.
fn generate_recovery_codes() -> Result<RecoveryCodes, ErrorCode> {
    let argon2 = Argon2::default();
    let mut codes = Vec::with_capacity(RECOVERY_CODES);
    let mut hashes = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        let mut random = Zeroizing::new([0u8; 32]);
        OsRng
            .try_fill_bytes(random.as_mut())
            .map_err(|_| ErrorCode::ServiceUnavailable)?;
        let (code_bytes, salt_bytes) = random.split_at(16);
        let code = BASE32_NOPAD.encode(code_bytes);
        let salt = SaltString::encode_b64(salt_bytes).map_err(|_| ErrorCode::General)?;
        let hash = argon2
            .hash_password(code.as_bytes(), &salt)
            .map_err(|_| ErrorCode::General)?;
        codes.push(code);
        hashes.push(hash.to_string());
    }
    Ok(RecoveryCodes { codes, hashes })
}
