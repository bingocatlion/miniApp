//! Time-based OTP verification for console sign-in.

use hmac::{Hmac, Mac};
use mp_kernel::kms::KmsEnvelope;
use sha1::Sha1;
use std::sync::Arc;
use subtle::ConstantTimeEq;

use crate::errors::ErrorCode;

const STEP_SECONDS: i64 = 30;
pub(super) const SECRET_BYTES: usize = 20;

/// Opens a stored console TOTP key and verifies a six-digit authenticator code.
pub(super) struct ConsoleTotp {
    kms: Arc<dyn KmsEnvelope>,
    key_ref: String,
}

impl ConsoleTotp {
    /// Uses the same envelope key as the console enrollment service.
    pub(super) fn new(kms: Arc<dyn KmsEnvelope>, key_ref: String) -> Self {
        Self { kms, key_ref }
    }

    /// Protects a newly generated authenticator with the same key used for verification.
    #[cfg(feature = "redis-cache")]
    pub(super) async fn seal(&self, secret: &[u8]) -> Result<Vec<u8>, ErrorCode> {
        self.kms
            .wrap(&self.key_ref, secret)
            .await
            .map_err(|_| ErrorCode::ServiceUnavailable)
    }

    /// Returns the matched time step so the writer can atomically reject replays.
    pub(super) async fn verify(
        &self,
        envelope: &[u8],
        unix_seconds: i64,
        submitted: &str,
    ) -> Result<Option<i64>, ErrorCode> {
        let secret = self
            .kms
            .unwrap(&self.key_ref, envelope)
            .await
            .map_err(|_| ErrorCode::ServiceUnavailable)?;
        if secret.len() != SECRET_BYTES {
            return Err(ErrorCode::ServiceUnavailable);
        }
        Ok(matching_step(&secret, unix_seconds, submitted))
    }
}

/// Matches ASCII digits against the current, preceding and following RFC 6238 steps.
fn matching_step(secret: &[u8], unix_seconds: i64, submitted: &str) -> Option<i64> {
    if unix_seconds < 0 || submitted.len() != 6 || !submitted.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let submitted = submitted.parse::<u32>().ok()?.to_be_bytes();
    let counter = unix_seconds / STEP_SECONDS;
    let mut matched = None;
    for step in (counter - 1).max(0)..=counter + 1 {
        let expected = totp_value(secret, step, 1_000_000).to_be_bytes();
        if bool::from(expected.ct_eq(&submitted)) {
            matched = Some(step);
        }
    }
    matched
}

/// Implements HOTP dynamic truncation over the time step as an eight-byte big-endian counter.
fn totp_value(secret: &[u8], step: i64, modulus: u32) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let bytes: [u8; 4] = digest[offset..offset + 4]
        .try_into()
        .expect("SHA-1 truncation");
    (u32::from_be_bytes(bytes) & 0x7fff_ffff) % modulus
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn matches_all_sha1_vectors_from_rfc6238_appendix_b() {
        for (seconds, expected) in [
            (59, 94_287_082),
            (1_111_111_109, 7_081_804),
            (1_111_111_111, 14_050_471),
            (1_234_567_890, 89_005_924),
            (2_000_000_000, 69_279_037),
            (20_000_000_000, 65_353_130),
        ] {
            let step = seconds / STEP_SECONDS;
            assert_eq!(totp_value(SECRET, step, 100_000_000), expected);
            let code = format!("{:06}", expected % 1_000_000);
            assert_eq!(matching_step(SECRET, seconds, &code), Some(step));
        }
    }

    #[test]
    fn accepts_only_the_documented_time_window_and_six_ascii_digits() {
        for timestamp in [0, 30, 59, 60, 89] {
            assert_eq!(matching_step(SECRET, timestamp, "287082"), Some(1));
        }
        for timestamp in [-1, 90, i64::MAX] {
            assert_eq!(matching_step(SECRET, timestamp, "287082"), None);
        }
        for malformed in ["+87082", "287082 ", "２８７０８２", "28708", "94287082"] {
            assert_eq!(matching_step(SECRET, 59, malformed), None);
        }
    }
}
