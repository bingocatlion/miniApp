//! Proof binding an IM call encryption key to the platform device signing identity.

use crate::{device_certificate::VerifiedDeviceCertificate, ids::PublicIdKind};

const DOMAIN: &[u8] = b"mp-im:call-device-key:v1\0";

/// The application, account and device coordinates established by the authorized Wire2 session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CallDeviceKeyOwner<'a> {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub device_key_ref: &'a str,
}

/// A device's X25519 public key, revision and Unix-second expiry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CallDeviceKeyStatement<'a> {
    pub owner: CallDeviceKeyOwner<'a>,
    pub revision: i64,
    pub expires_at: i64,
    pub public_key: [u8; 32],
}

/// The validation stage that rejected a call encryption key proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CallDeviceKeyProofError {
    #[error("invalid call device key statement")]
    Statement,
    #[error("call device key proof belongs to a different device")]
    Owner,
    #[error("call device key proof is outside the certificate validity")]
    Expired,
    #[error("invalid call device key proof signature")]
    Signature,
}

impl CallDeviceKeyStatement<'_> {
    /// Encodes the canonical input for the existing Ed25519 device signer.
    pub fn signing_input(&self) -> Result<Vec<u8>, CallDeviceKeyProofError> {
        let owner = self.owner;
        if owner.app_id < 0
            || owner.account_id <= 0
            || owner.device_id <= 0
            || self.revision <= 0
            || self.expires_at <= 0
            || PublicIdKind::DeviceKey
                .decode(owner.device_key_ref)
                .is_none()
        {
            return Err(CallDeviceKeyProofError::Statement);
        }
        let mut input = Vec::with_capacity(DOMAIN.len() + 5 * 8 + 32 + 32);
        input.extend_from_slice(DOMAIN);
        for number in [
            owner.app_id,
            owner.account_id,
            owner.device_id,
            self.revision,
            self.expires_at,
        ] {
            input.extend_from_slice(&number.to_be_bytes());
        }
        input.extend_from_slice(owner.device_key_ref.as_bytes());
        input.extend_from_slice(&self.public_key);
        Ok(input)
    }

    /// Verifies that the certified device authorized the key for the current owner and time.
    pub fn verify(
        &self,
        owner: CallDeviceKeyOwner<'_>,
        certificate: &VerifiedDeviceCertificate<'_>,
        now_seconds: i64,
        signature: &[u8; 64],
    ) -> Result<(), CallDeviceKeyProofError> {
        let claims = certificate.claims();
        if self.owner != owner || claims.device_key_ref != owner.device_key_ref {
            return Err(CallDeviceKeyProofError::Owner);
        }
        if now_seconds < 0 || self.expires_at <= now_seconds || self.expires_at > claims.not_after {
            return Err(CallDeviceKeyProofError::Expired);
        }
        certificate
            .verify_possession(&self.signing_input()?, signature)
            .map_err(|_| CallDeviceKeyProofError::Signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device_certificate::{
        signing_key_id, DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        DEVICE_CERTIFICATE_VERSION,
    };
    use crate::ids::PublicIdKind;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::Value;

    /// Uses the shared browser fixture against a separately issued Auth device certificate.
    #[test]
    fn should_verify_shared_call_device_key_proof_only_for_the_authenticated_owner() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../docs/contracts/fixtures/wire2-call-device-key-proof.json"
        ))
        .unwrap();
        let number = |value: &Value| value.as_str().unwrap().parse::<i64>().unwrap();
        let app = &fixture["scope"];
        let owner = CallDeviceKeyOwner {
            app_id: number(&app["appId"]),
            account_id: number(&app["userId"]),
            device_id: app["deviceRef"].as_str().unwrap()[4..].parse().unwrap(),
            device_key_ref: app["deviceKeyRef"].as_str().unwrap(),
        };
        let statement = CallDeviceKeyStatement {
            owner,
            revision: number(&fixture["revision"]),
            expires_at: number(&fixture["expiresAt"]),
            public_key: hex::decode(fixture["publicKeyHex"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        };
        let signature = hex::decode(fixture["signatureHex"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let issuer = Ed25519KeyPair::from_seed_unchecked(&[34; 32]).unwrap();
        let issuer_key = issuer.public_key().as_ref().try_into().unwrap();
        let tenant = PublicIdKind::Tenant.encode(7);
        let host = PublicIdKind::Host.encode(8);
        let before = statement.expires_at - 1;
        let payload = DeviceCertificatePayload::from_claims(DeviceCertificateClaims {
            version: DEVICE_CERTIFICATE_VERSION,
            serial: [1; 16],
            tenant_ref: tenant.clone(),
            host_ref: host.clone(),
            device_key_ref: owner.device_key_ref.to_owned(),
            user_ref: PublicIdKind::EndUser.encode(9),
            public_key: hex::decode(fixture["signingPublicKeyHex"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
            not_before: before - 300,
            not_after: statement.expires_at,
            kid: signing_key_id(issuer_key),
        })
        .unwrap();
        let certificate = SignedDeviceCertificate {
            signature: issuer
                .sign(&payload.signing_input())
                .as_ref()
                .try_into()
                .unwrap(),
            payload,
        };
        let verified = certificate
            .verify(issuer_key, &tenant, &host, before)
            .unwrap();

        assert_eq!(
            hex::encode(statement.signing_input().unwrap()),
            fixture["signingInputHex"].as_str().unwrap()
        );
        assert!(statement
            .verify(owner, &verified, before, &signature)
            .is_ok());
        assert_eq!(
            statement.verify(
                CallDeviceKeyOwner {
                    device_id: 99,
                    ..owner
                },
                &verified,
                before,
                &signature
            ),
            Err(CallDeviceKeyProofError::Owner),
        );
        assert_eq!(
            statement.verify(owner, &verified, statement.expires_at, &signature),
            Err(CallDeviceKeyProofError::Expired)
        );
        assert_eq!(
            CallDeviceKeyStatement {
                public_key: [1; 32],
                ..statement
            }
            .verify(owner, &verified, before, &signature),
            Err(CallDeviceKeyProofError::Signature),
        );
        assert_eq!(
            CallDeviceKeyStatement {
                expires_at: statement.expires_at + 1,
                ..statement
            }
            .verify(owner, &verified, before, &signature),
            Err(CallDeviceKeyProofError::Expired),
        );
    }
}
