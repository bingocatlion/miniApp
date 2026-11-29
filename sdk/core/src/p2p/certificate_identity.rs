//! Identity of a device certified by a platform issuer.

use std::{collections::HashMap, sync::Arc};

use mp_kernel::device_certificate::{
    signing_key_id, SignedDeviceCertificate, VerifiedDeviceCertificate,
};

use crate::{
    device_session::DeviceSigner,
    errors::{Result, SdkError},
};

/// A platform certificate, its local signing port and trusted platform issuer keys.
pub struct P2pCertificateIdentity {
    #[cfg(feature = "p2p-iroh")]
    wire: String,
    #[cfg(feature = "p2p-iroh")]
    not_after: i64,
    signer: Arc<dyn DeviceSigner>,
    issuers: HashMap<String, [u8; 32]>,
    tenant: String,
    host: String,
}

impl P2pCertificateIdentity {
    /// Verifies a device certificate using public keys from the trusted platform issuer.
    pub fn new(
        wire: String,
        signer: Arc<dyn DeviceSigner>,
        issuer_keys: Vec<[u8; 32]>,
    ) -> Result<Self> {
        let certificate = decode_certificate(&wire)?;
        let claims = certificate.payload.claims();
        let identity = Self {
            #[cfg(feature = "p2p-iroh")]
            wire,
            #[cfg(feature = "p2p-iroh")]
            not_after: claims.not_after,
            signer,
            issuers: issuer_keys
                .into_iter()
                .map(|key| (signing_key_id(&key), key))
                .collect(),
            tenant: claims.tenant_ref.clone(),
            host: claims.host_ref.clone(),
        };
        let verified = identity.verify_certificate(&certificate)?;
        if verified.claims().public_key != identity.signer.public_key() {
            return Err(authentication_failed());
        }
        Ok(identity)
    }

    /// Parses the issuer's Ed25519 verification keys and checks the expected device.
    #[cfg(feature = "updates")]
    pub(crate) fn from_issuer_response(
        wire: String,
        signer: Arc<dyn DeviceSigner>,
        body: &[u8],
    ) -> Result<Self> {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

        #[derive(serde::Deserialize)]
        struct KeySet {
            keys: Vec<serde_json::Value>,
        }
        let key_set: KeySet = serde_json::from_slice(body).map_err(|_| authentication_failed())?;
        let mut keys = Vec::new();
        for jwk in key_set.keys {
            let field = |name| jwk.get(name).and_then(serde_json::Value::as_str);
            if field("kty") != Some("OKP")
                || field("crv") != Some("Ed25519")
                || jwk
                    .get("alg")
                    .is_some_and(|value| value.as_str() != Some("EdDSA"))
                || jwk
                    .get("use")
                    .is_some_and(|value| value.as_str() != Some("sig"))
            {
                continue;
            }
            let key: [u8; 32] = URL_SAFE_NO_PAD
                .decode(field("x").ok_or_else(authentication_failed)?)
                .map_err(|_| authentication_failed())?
                .try_into()
                .map_err(|_| authentication_failed())?;
            if field("kid") != Some(signing_key_id(&key).as_str()) {
                return Err(authentication_failed());
            }
            keys.push(key);
        }
        Self::new(wire, signer, keys)
    }

    /// Checks the signature, validity and host scope of a presented certificate.
    pub(super) fn verify_certificate<'a>(
        &self,
        certificate: &'a SignedDeviceCertificate,
    ) -> Result<VerifiedDeviceCertificate<'a>> {
        let key = self
            .issuers
            .get(&certificate.payload.claims().kid)
            .ok_or_else(authentication_failed)?;
        certificate
            .verify(
                key,
                &self.tenant,
                &self.host,
                crate::time::utc_now().timestamp(),
            )
            .map_err(|_| authentication_failed())
    }

    /// Returns the platform-issued certificate as included in the proof transcript.
    #[cfg(feature = "p2p-iroh")]
    pub(super) fn wire(&self) -> &str {
        &self.wire
    }

    /// Returns the end of the local certificate's validity period.
    #[cfg(feature = "p2p-iroh")]
    pub(super) fn not_after(&self) -> i64 {
        self.not_after
    }

    /// Signs a challenge after checking that the local certificate is still valid.
    #[cfg(feature = "p2p-iroh")]
    pub(super) async fn sign(&self, challenge: &[u8]) -> Result<Vec<u8>> {
        let local = decode_certificate(&self.wire)?;
        self.verify_certificate(&local)?;
        self.signer
            .sign(challenge)
            .await
            .map(|signature| signature.to_vec())
            .map_err(|_| authentication_failed())
    }
}

/// Parses a certificate without logging its contents.
pub(super) fn decode_certificate(wire: &str) -> Result<SignedDeviceCertificate> {
    SignedDeviceCertificate::decode(wire).map_err(|_| authentication_failed())
}

/// Returns an authentication failure without disclosing proof or certificate data.
pub(super) fn authentication_failed() -> SdkError {
    SdkError::Auth("P2P device authentication failed".into())
}
