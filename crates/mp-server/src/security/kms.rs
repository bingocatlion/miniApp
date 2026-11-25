//! KMS envelope interface shared by identity and distribution.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use async_trait::async_trait;
#[cfg(feature = "diesel-backend")]
use ed25519_dalek::{Signer, SigningKey};
use rand::{rngs::OsRng, RngCore};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zeroize::Zeroizing;

const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const FORMAT_VERSION: u8 = 1;

/// Encrypts secrets under a named key without exposing the wrapping key.
#[async_trait]
pub trait KmsEnvelope: Send + Sync {
    /// Protects a secret under the given key reference.
    async fn wrap(&self, key_ref: &str, plaintext: &[u8]) -> Result<Vec<u8>, KmsEnvelopeError>;

    /// Authenticates and decrypts a secret under the same key reference.
    async fn unwrap(
        &self,
        key_ref: &str,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError>;
}

/// Ed25519 signing capability bound to a specific verification key.
#[async_trait]
pub trait DeviceCertificateSigningKey: Send + Sync {
    /// Returns the public key for the configured KMS key.
    fn public_key(&self) -> [u8; 32];

    /// Signs the original, domain-separated certificate payload.
    async fn sign(&self, payload: &[u8]) -> Result<[u8; 64], DeviceCertificateSigningError>;
}

/// An unavailable KMS signature without provider or key details.
#[derive(Debug, thiserror::Error)]
#[error("device certificate signing unavailable")]
pub struct DeviceCertificateSigningError;

/// Development implementation of the device signing capability.
#[cfg(feature = "diesel-backend")]
pub struct LocalDeviceCertificateSigningKey {
    signing_key: SigningKey,
}

#[cfg(feature = "diesel-backend")]
impl LocalDeviceCertificateSigningKey {
    /// Opens a separate seed file for the local development signer.
    pub(crate) fn from_file(run_mode: &str, path: &Path) -> Result<Self, KmsEnvelopeError> {
        if run_mode != "development" {
            return Err(KmsEnvelopeError::LocalForbidden);
        }
        let seed =
            read_local_key_file(path).ok_or(KmsEnvelopeError::InvalidLocalCertificateKeyFile)?;
        let seed = seed
            .as_slice()
            .try_into()
            .map_err(|_| KmsEnvelopeError::InvalidLocalCertificateKeyFile)?;
        let signing_key = SigningKey::from_bytes(seed);
        tracing::debug!("loaded development device certificate signing key");
        Ok(Self { signing_key })
    }
}

#[cfg(feature = "diesel-backend")]
#[async_trait]
impl DeviceCertificateSigningKey for LocalDeviceCertificateSigningKey {
    /// Returns the verification key selected by the local configuration.
    fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    /// Signs bytes inside the local signing provider.
    async fn sign(&self, payload: &[u8]) -> Result<[u8; 64], DeviceCertificateSigningError> {
        Ok(self.signing_key.sign(payload).to_bytes())
    }
}

/// A failure that can be reported without exposing key material or its location.
#[derive(Debug, thiserror::Error)]
pub enum KmsEnvelopeError {
    #[error("local KMS requires RUN_MODE=development")]
    LocalForbidden,
    #[error("KMS_LOCAL_KEY_FILE must be a readable file containing exactly 32 bytes")]
    InvalidLocalKeyFile,
    #[error(
        "DEVICE_CERT_SIGNING_KEY_REF must name a readable local file containing exactly 32 bytes"
    )]
    InvalidLocalCertificateKeyFile,
    #[error("configured KMS backend is unavailable in this build")]
    BackendUnavailable,
    #[error("KMS encryption unavailable")]
    EncryptionUnavailable,
    #[error("KMS envelope authentication failed")]
    AuthenticationFailed,
}

/// Development KMS backed by a file containing one wrapping key.
pub struct LocalKmsEnvelope {
    wrapping_key: Zeroizing<Vec<u8>>,
}

impl LocalKmsEnvelope {
    /// Opens a 32-byte binary key file without reading it outside development.
    pub fn from_file(run_mode: &str, path: &Path) -> Result<Self, KmsEnvelopeError> {
        if run_mode != "development" {
            return Err(KmsEnvelopeError::LocalForbidden);
        }

        let wrapping_key =
            read_local_key_file(path).ok_or(KmsEnvelopeError::InvalidLocalKeyFile)?;
        tracing::debug!("loaded development KMS key");
        Ok(Self { wrapping_key })
    }

    /// Constructs a cipher from the key length checked at startup.
    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(&self.wrapping_key).expect("validated AES-256 key length")
    }
}

/// Reads one bounded, zeroizing binary key without exposing its path in errors.
fn read_local_key_file(path: &Path) -> Option<Zeroizing<Vec<u8>>> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() != KEY_BYTES as u64 {
        return None;
    }
    let mut key = Zeroizing::new(Vec::with_capacity(KEY_BYTES + 1));
    File::open(path)
        .and_then(|file| file.take((KEY_BYTES + 1) as u64).read_to_end(&mut key))
        .ok()?;
    (key.len() == KEY_BYTES).then_some(key)
}

#[async_trait]
impl KmsEnvelope for LocalKmsEnvelope {
    /// Protects a secret using the local key.
    async fn wrap(&self, key_ref: &str, plaintext: &[u8]) -> Result<Vec<u8>, KmsEnvelopeError> {
        let mut nonce = [0u8; NONCE_BYTES];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| KmsEnvelopeError::EncryptionUnavailable)?;
        let sealed = self
            .cipher()
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: key_ref.as_bytes(),
                },
            )
            .map_err(|_| KmsEnvelopeError::EncryptionUnavailable)?;

        let mut envelope = Vec::with_capacity(1 + NONCE_BYTES + sealed.len());
        envelope.push(FORMAT_VERSION);
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&sealed);
        tracing::debug!("wrapped secret with development KMS");
        Ok(envelope)
    }

    /// Opens a secret protected by the local key.
    async fn unwrap(
        &self,
        key_ref: &str,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
        let (nonce, sealed) = envelope
            .strip_prefix(&[FORMAT_VERSION])
            .and_then(|body| body.split_at_checked(NONCE_BYTES))
            .filter(|(_, sealed)| sealed.len() >= TAG_BYTES)
            .ok_or(KmsEnvelopeError::AuthenticationFailed)?;
        let plaintext = self
            .cipher()
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: sealed,
                    aad: key_ref.as_bytes(),
                },
            )
            .map_err(|_| KmsEnvelopeError::AuthenticationFailed)?;
        tracing::debug!("unwrapped secret with development KMS");
        Ok(Zeroizing::new(plaintext))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new provider using the same file can authenticate and decrypt stored secrets.
    #[tokio::test]
    async fn should_restore_wrapped_secret_when_key_file_is_reopened() {
        // given
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("key");
        std::fs::write(&path, [0x27_u8; 32]).unwrap();
        let reader = LocalKmsEnvelope::from_file("development", &path).unwrap();
        let writer = LocalKmsEnvelope::from_file("development", &path).unwrap();
        let key_ref = "local:host-wrap";
        let plaintext = b"synthetic test material";

        // when
        let envelope = writer.wrap(key_ref, plaintext).await.unwrap();
        let restored = reader.unwrap(key_ref, &envelope).await.unwrap();

        // then
        assert_eq!(restored.as_slice(), plaintext);
        assert!(!envelope
            .windows(plaintext.len())
            .any(|part| part == plaintext));
    }

    /// Different nonces, authentication scope and file-backed key all affect the envelope.
    #[tokio::test]
    async fn should_reject_modified_envelopes_and_mismatched_key_references() {
        // given
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("key");
        std::fs::write(&path, [0x27_u8; KEY_BYTES]).unwrap();
        let kms = LocalKmsEnvelope::from_file("development", &path).unwrap();
        let key_ref = "local:cdn";
        let plaintext = [0x81_u8; KEY_BYTES];
        let envelope = kms.wrap(key_ref, &plaintext).await.unwrap();
        let mut modified = envelope.clone();
        *modified.last_mut().unwrap() ^= 1;
        let mut unknown_version = envelope.clone();
        unknown_version[0] = 0;
        std::fs::write(&path, [0x44_u8; KEY_BYTES]).unwrap();
        let other_kms = LocalKmsEnvelope::from_file("development", &path).unwrap();

        // when / then
        let second = kms.wrap(key_ref, &plaintext).await.unwrap();
        assert_ne!(&envelope[1..1 + NONCE_BYTES], &second[1..1 + NONCE_BYTES]);
        for (provider, reference, blob) in [
            (&kms, "local:host", envelope.as_slice()),
            (&kms, key_ref, modified.as_slice()),
            (&kms, key_ref, unknown_version.as_slice()),
            (&kms, key_ref, &envelope[..1 + NONCE_BYTES]),
            (&other_kms, key_ref, envelope.as_slice()),
        ] {
            assert!(matches!(
                provider.unwrap(reference, blob).await,
                Err(KmsEnvelopeError::AuthenticationFailed)
            ));
        }
    }
}
