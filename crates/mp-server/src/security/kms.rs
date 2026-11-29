//! Secret wrapping and the host's device certificate signing capability.

use async_trait::async_trait;
#[cfg(feature = "diesel-backend")]
use ed25519_dalek::{Signer, SigningKey};
#[cfg(feature = "diesel-backend")]
use mp_kernel::kms::read_local_key_file;
pub use mp_kernel::kms::{KmsEnvelope, KmsEnvelopeError, LocalKmsEnvelope};
#[cfg(feature = "diesel-backend")]
use std::path::Path;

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
