//! Wire representation of an ADR-0003 platform device certificate.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ids::PublicIdKind;

/// Version of the platform device certificate payload.
pub const DEVICE_CERTIFICATE_VERSION: u8 = 1;
/// Maximum certificate lifetime measured from its issuance timestamp.
pub const MAX_LIFETIME_SECONDS: i64 = 86_400;
const SIGNING_DOMAIN: &[u8] = b"mp-device-cert-v1\0";
const MAX_WIRE_LENGTH: usize = 2048;
const KEY_ID_LENGTH: usize = 16;

/// Identifies the Ed25519 signing key by the leading base32 characters of its SHA-256 digest.
pub fn signing_key_id(public_key: &[u8; 32]) -> String {
    BASE32_NOPAD.encode(&Sha256::digest(public_key))[..KEY_ID_LENGTH].to_owned()
}

/// Public claims attesting to one device and its terminal user binding.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceCertificateClaims {
    pub version: u8,
    #[serde(with = "serde_bytes")]
    pub serial: [u8; 16],
    pub tenant_ref: String,
    pub host_ref: String,
    pub device_key_ref: String,
    pub user_ref: String,
    #[serde(with = "serde_bytes")]
    pub public_key: [u8; 32],
    pub not_before: i64,
    pub not_after: i64,
    pub kid: String,
}

impl DeviceCertificateClaims {
    /// Validates the protocol version, canonical public references and signature metadata.
    fn validate(&self) -> Result<(), DeviceCertificateError> {
        let references = [
            (PublicIdKind::Tenant, self.tenant_ref.as_str()),
            (PublicIdKind::Host, self.host_ref.as_str()),
            (PublicIdKind::DeviceKey, self.device_key_ref.as_str()),
            (PublicIdKind::EndUser, self.user_ref.as_str()),
        ];
        let lifetime = self.not_after.checked_sub(self.not_before);
        if self.version != DEVICE_CERTIFICATE_VERSION
            || !references
                .into_iter()
                .all(|(kind, value)| kind.decode(value).is_some())
            || !matches!(lifetime, Some(1..=MAX_LIFETIME_SECONDS))
            || self.kid.len() != KEY_ID_LENGTH
            || !self
                .kid
                .bytes()
                .all(|byte| matches!(byte, b'A'..=b'Z' | b'2'..=b'7'))
        {
            return Err(DeviceCertificateError::Claims);
        }
        Ok(())
    }
}

/// The exact CBOR bytes covered by an Ed25519 signature and their decoded claims.
pub struct DeviceCertificatePayload {
    claims: DeviceCertificateClaims,
    cbor: Vec<u8>,
}

/// A wire certificate. Callers verify its signature before trusting its claims.
pub struct SignedDeviceCertificate {
    pub payload: DeviceCertificatePayload,
    pub signature: [u8; 64],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CertificateEnvelope {
    #[serde(with = "serde_bytes")]
    payload: Vec<u8>,
    #[serde(with = "serde_bytes")]
    signature: [u8; 64],
}

/// Input that could not be encoded or decoded as a device certificate.
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum DeviceCertificateError {
    #[error("invalid device certificate encoding")]
    Encoding,
    #[error("invalid device certificate claims")]
    Claims,
}

impl DeviceCertificatePayload {
    /// Encodes the claims as the wire certificate's signed payload.
    pub fn from_claims(claims: DeviceCertificateClaims) -> Result<Self, DeviceCertificateError> {
        claims.validate()?;
        let cbor = serde_cbor::to_vec(&claims).map_err(|_| DeviceCertificateError::Encoding)?;
        Ok(Self { claims, cbor })
    }

    /// Returns the domain-prefixed bytes supplied to the signer.
    pub fn signing_input(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(SIGNING_DOMAIN.len() + self.cbor.len());
        bytes.extend_from_slice(SIGNING_DOMAIN);
        bytes.extend_from_slice(&self.cbor);
        bytes
    }

    /// Returns the parsed public claims.
    pub fn claims(&self) -> &DeviceCertificateClaims {
        &self.claims
    }
}

impl SignedDeviceCertificate {
    /// Encodes the signed payload and its detached signature for transport.
    pub fn encode(&self) -> Result<String, DeviceCertificateError> {
        let envelope = CertificateEnvelope {
            payload: self.payload.cbor.clone(),
            signature: self.signature,
        };
        let cbor = serde_cbor::to_vec(&envelope).map_err(|_| DeviceCertificateError::Encoding)?;
        Ok(URL_SAFE_NO_PAD.encode(cbor))
    }

    /// Parses the envelope and retains the original bytes for signature verification.
    pub fn decode(wire: &str) -> Result<Self, DeviceCertificateError> {
        if wire.len() > MAX_WIRE_LENGTH {
            return Err(DeviceCertificateError::Encoding);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(wire)
            .map_err(|_| DeviceCertificateError::Encoding)?;
        let envelope: CertificateEnvelope =
            serde_cbor::from_slice(&bytes).map_err(|_| DeviceCertificateError::Encoding)?;
        let claims: DeviceCertificateClaims = serde_cbor::from_slice(&envelope.payload)
            .map_err(|_| DeviceCertificateError::Encoding)?;
        claims.validate()?;
        Ok(Self {
            payload: DeviceCertificatePayload {
                claims,
                cbor: envelope.payload,
            },
            signature: envelope.signature,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
    use serde_cbor::Value;

    /// Provides public references independently of host account profile data.
    fn claims() -> DeviceCertificateClaims {
        DeviceCertificateClaims {
            version: 1,
            serial: [0x10; 16],
            tenant_ref: PublicIdKind::Tenant.encode(1),
            host_ref: PublicIdKind::Host.encode(2),
            device_key_ref: PublicIdKind::DeviceKey.encode(3),
            user_ref: PublicIdKind::EndUser.encode(4),
            public_key: [0x20; 32],
            not_before: 1_800_000_000,
            not_after: 1_800_007_200,
            kid: "JBSWY3DPEHPK3PXP".into(),
        }
    }

    /// Verifies the public wire fields and the Ed25519 signature over the original payload.
    #[test]
    fn should_round_trip_public_claims_and_sign_original_cbor() {
        let claims = claims();
        let signer = Ed25519KeyPair::from_seed_unchecked(&[0x30; 32]).unwrap();
        let payload = DeviceCertificatePayload::from_claims(claims.clone()).unwrap();
        let input = payload.signing_input();
        let cbor = input.strip_prefix(b"mp-device-cert-v1\0").unwrap();
        let Value::Map(fields) = serde_cbor::from_slice(cbor).unwrap() else {
            panic!("claims must be a CBOR map");
        };
        assert_eq!(fields.len(), 10);
        assert_eq!(
            fields.get(&Value::Text("serial".into())),
            Some(&Value::Bytes(vec![0x10; 16]))
        );
        assert_eq!(
            fields.get(&Value::Text("public_key".into())),
            Some(&Value::Bytes(vec![0x20; 32]))
        );
        let signature = signer.sign(&input).as_ref().try_into().unwrap();
        let wire = SignedDeviceCertificate { payload, signature }
            .encode()
            .unwrap();
        assert!(!wire.contains('='));
        let parsed = SignedDeviceCertificate::decode(&wire).unwrap();
        assert_eq!(parsed.payload.claims(), &claims);
        assert_eq!(parsed.payload.signing_input(), input);
        assert_eq!(parsed.signature, signature);
        UnparsedPublicKey::new(&ED25519, signer.public_key())
            .verify(&parsed.payload.signing_input(), &parsed.signature)
            .unwrap();
    }

    /// Rejects unsupported versions, private identifiers and invalid lifetimes at both boundaries.
    #[test]
    fn should_reject_invalid_claims_on_encode_and_decode() {
        let base = claims();
        let invalid = [
            DeviceCertificateClaims {
                version: 2,
                ..base.clone()
            },
            DeviceCertificateClaims {
                tenant_ref: "tenant@example.test".into(),
                ..base.clone()
            },
            DeviceCertificateClaims {
                host_ref: base.user_ref.clone(),
                ..base.clone()
            },
            DeviceCertificateClaims {
                device_key_ref: base.host_ref.clone(),
                ..base.clone()
            },
            DeviceCertificateClaims {
                user_ref: "+8613812345678".into(),
                ..base.clone()
            },
            DeviceCertificateClaims {
                not_after: base.not_before,
                ..base.clone()
            },
            DeviceCertificateClaims {
                not_after: base.not_before + 86_401,
                ..base.clone()
            },
            DeviceCertificateClaims {
                not_before: i64::MIN,
                not_after: i64::MAX,
                ..base.clone()
            },
            DeviceCertificateClaims {
                kid: "JBSWY3DPEHPK3PX0".into(),
                ..base.clone()
            },
        ];
        for claims in invalid {
            assert!(
                DeviceCertificatePayload::from_claims(claims.clone()).is_err(),
                "{claims:?}"
            );
            let envelope = CertificateEnvelope {
                payload: serde_cbor::to_vec(&claims).unwrap(),
                signature: [0; 64],
            };
            let wire = URL_SAFE_NO_PAD.encode(serde_cbor::to_vec(&envelope).unwrap());
            assert!(
                SignedDeviceCertificate::decode(&wire).is_err(),
                "{claims:?}"
            );
        }
        let full_day = DeviceCertificateClaims {
            not_after: base.not_before + 86_400,
            ..base
        };
        assert!(DeviceCertificatePayload::from_claims(full_day).is_ok());
    }

    /// Rejects truncated or oversized wire envelopes before any signature verification.
    #[test]
    fn should_reject_malformed_wire_envelopes() {
        for wire in ["A".to_owned(), "A".repeat(MAX_WIRE_LENGTH + 1)] {
            assert!(matches!(
                SignedDeviceCertificate::decode(&wire),
                Err(DeviceCertificateError::Encoding)
            ));
        }
    }
}
