//! Prepares a console authenticator and stores only its sealed pending state.

use std::{sync::Arc, time::Duration};

use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use data_encoding::BASE32_NOPAD;
use mp_infra::cache::CacheClient;
use mp_kernel::kms::KmsEnvelope;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use rand::{rngs::OsRng, RngCore};
use serde::Serialize;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{errors::ErrorCode, repository::diesel_impl::console_sessions::PgConsoleSessions};

use super::{
    console::{Audience, ConsoleIdentity},
    console_totp::SECRET_BYTES,
};

const ENROLL_TTL: u64 = 600;
const CACHE_TIMEOUT: Duration = Duration::from_millis(500);
const RECOVERY_CODES: usize = 10;

/// Prepares authenticator enrollment for a verified console session.
pub struct ConsoleMfaEnrollment {
    sessions: PgConsoleSessions,
    cache: CacheClient,
    kms: Arc<dyn KmsEnvelope>,
    key_ref: String,
}

/// Setup details delivered only in the enrollment response.
#[derive(Serialize)]
pub(crate) struct EnrollmentSetup {
    challenge_id: Uuid,
    otpauth_uri: String,
    recovery_codes: Vec<String>,
    expires_in: u64,
}

/// Redis stores the challenge and the protected values needed for later confirmation.
#[derive(Serialize)]
struct PendingEnrollment {
    challenge_id: Uuid,
    secret_enc: Vec<u8>,
    recovery_hashes: Vec<String>,
}

impl ConsoleMfaEnrollment {
    /// Configures the session authority, ephemeral store and KMS enrollment key.
    pub fn new(
        sessions: PgConsoleSessions,
        cache: CacheClient,
        kms: Arc<dyn KmsEnvelope>,
        key_ref: String,
    ) -> Self {
        Self {
            sessions,
            cache,
            kms,
            key_ref,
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
        let secret_enc = self
            .kms
            .wrap(&self.key_ref, seed.as_ref())
            .await
            .map_err(|_| ErrorCode::ServiceUnavailable)?;
        let RecoveryCodes { codes, hashes } = actix_web::web::block(generate_recovery_codes)
            .await
            .map_err(|_| ErrorCode::ServiceUnavailable)??;
        let challenge_id = Uuid::new_v4();
        let pending = PendingEnrollment {
            challenge_id,
            secret_enc,
            recovery_hashes: hashes,
        };
        let pending = serde_json::to_vec(&pending).map_err(|_| ErrorCode::General)?;
        let key = format!(
            "mp:mfa:enroll:{}:{}:{}",
            identity.user_id, identity.tenant_id, identity.session_id
        );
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
