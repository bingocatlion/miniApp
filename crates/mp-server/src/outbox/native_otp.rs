//! Records a sealed notification intent alongside native OTP issuance.

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Text, Timestamptz, Uuid as SqlUuid},
    RunQueryDsl,
};
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::TenantTxConn;
use crate::repository::RepositoryError;

const NONCE_LEN: usize = 12;
const ENVELOPE_VERSION: u8 = 1;

mod sender;

pub use sender::{NativeOtpSender, NativeOtpTransport};

/// Notification channel derived from the normalized login identifier.
#[derive(Clone, Copy)]
pub(crate) enum NativeOtpChannel {
    Email,
    Sms,
}

impl NativeOtpChannel {
    /// Returns the queue channel and its byte in the authenticated metadata.
    fn encoding(self) -> (&'static str, u8) {
        match self {
            Self::Email => ("email", 1),
            Self::Sms => ("sms", 2),
        }
    }
}

/// Sensitive delivery data borrowed only for the enclosing Auth transaction.
pub(crate) struct NativeOtpDelivery<'a> {
    pub challenge_id: Uuid,
    pub channel: NativeOtpChannel,
    pub destination: &'a str,
    pub code: &'a str,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Seals a notification and attaches it to the challenge in the current tenant instance.
pub(crate) fn enqueue(
    tx: &mut TenantTxConn<'_>,
    intent: NativeOtpDelivery<'_>,
    tenant_key: &[u8; 32],
) -> Result<(), RepositoryError> {
    let tenant = tx.tenant_id();
    let (channel, marker) = intent.channel.encoding();
    let envelope = seal(tenant, marker, &intent, tenant_key)?;
    let inserted = diesel::sql_query(
        "INSERT INTO mp_notify.native_otp_delivery
           (challenge_id, tenant_id, channel, envelope, created_at, expires_at, next_attempt_at)
         SELECT id, tenant_id, $3, $4, created_at, expires_at, created_at
         FROM mp_auth.native_otp_challenge
         WHERE id = $1 AND tenant_id = $2 AND created_at = $5 AND expires_at = $6",
    )
    .bind::<SqlUuid, _>(intent.challenge_id)
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(channel)
    .bind::<Binary, _>(envelope.as_slice())
    .bind::<Timestamptz, _>(intent.created_at)
    .bind::<Timestamptz, _>(intent.expires_at)
    .execute(tx.connection())?;
    if inserted != 1 {
        return Err(RepositoryError::NotFound(
            "native OTP delivery challenge".into(),
        ));
    }
    tracing::debug!(tenant_id = %tenant, channel, "queued protected native OTP notification");
    Ok(())
}

/// Protects the code and destination with a delivery-only subkey and scope-bound metadata.
fn seal(
    tenant: Uuid,
    channel: u8,
    intent: &NativeOtpDelivery<'_>,
    tenant_key: &[u8; 32],
) -> Result<Vec<u8>, RepositoryError> {
    let unavailable = || RepositoryError::Internal("native OTP delivery encryption failed".into());
    let cipher = delivery_cipher(tenant_key)?;
    let mut nonce = [0; NONCE_LEN];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| unavailable())?;
    let aad = delivery_aad(tenant, intent.challenge_id, channel, intent.expires_at);
    let mut plaintext = Zeroizing::new(Vec::with_capacity(
        intent.code.len() + intent.destination.len(),
    ));
    plaintext.extend_from_slice(intent.code.as_bytes());
    plaintext.extend_from_slice(intent.destination.as_bytes());
    let encrypted = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| unavailable())?;
    let mut envelope = Vec::with_capacity(1 + nonce.len() + encrypted.len());
    envelope.push(ENVELOPE_VERSION);
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&encrypted);
    Ok(envelope)
}

/// Derives an encryption key separated from every other use of the tenant key.
fn delivery_cipher(tenant_key: &[u8; 32]) -> Result<Aes256Gcm, RepositoryError> {
    let unavailable = || RepositoryError::Internal("native OTP delivery key unavailable".into());
    let mut derived =
        <Hmac<Sha256> as Mac>::new_from_slice(tenant_key).map_err(|_| unavailable())?;
    derived.update(b"mp-native-otp:delivery-key:v1\0");
    let key = Zeroizing::new(<[u8; 32]>::from(derived.finalize().into_bytes()));
    Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| unavailable())
}

/// Encodes the authenticated tenant, challenge, channel and expiry.
fn delivery_aad(tenant: Uuid, challenge: Uuid, channel: u8, expires_at: DateTime<Utc>) -> [u8; 41] {
    let mut aad = [0; 41];
    aad[..16].copy_from_slice(tenant.as_bytes());
    aad[16..32].copy_from_slice(challenge.as_bytes());
    aad[32] = channel;
    aad[33..].copy_from_slice(&expires_at.timestamp_micros().to_be_bytes());
    aad
}

/// Opens a queued secret. Metadata changes invalidate the envelope.
fn open_delivery(
    tenant: Uuid,
    challenge_id: Uuid,
    channel: NativeOtpChannel,
    expires_at: DateTime<Utc>,
    envelope: &[u8],
    tenant_key: &[u8; 32],
) -> Option<Zeroizing<String>> {
    let (nonce, contents) = envelope
        .strip_prefix(&[ENVELOPE_VERSION])?
        .split_at_checked(NONCE_LEN)?;
    let nonce = <[u8; NONCE_LEN]>::try_from(nonce).ok()?;
    let aad = delivery_aad(tenant, challenge_id, channel.encoding().1, expires_at);
    let bytes = delivery_cipher(tenant_key)
        .ok()?
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: contents,
                aad: &aad,
            },
        )
        .ok()?;
    let data = String::from_utf8(bytes)
        .map_err(|err| {
            let _redacted = Zeroizing::new(err.into_bytes());
        })
        .ok()?;
    Some(Zeroizing::new(data))
}
