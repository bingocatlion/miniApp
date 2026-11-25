//! Issues a device certificate from a live authenticated SDK session.

use std::sync::Arc;

use ed25519_dalek::{Signature, VerifyingKey};
use mp_kernel::{
    device_certificate::{
        signing_key_id, DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        DEVICE_CERTIFICATE_VERSION, MAX_LIFETIME_SECONDS,
    },
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
};
use rand::{rngs::OsRng, RngCore};
use serde_json::json;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    monitoring::device_certificate_metrics,
    repository::{diesel_impl::device_session::DeviceSessionRepository, RepositoryError},
    security::kms::DeviceCertificateSigningKey,
    worker::Clock,
};

/// Issues device certificates through a signer bound to a platform KMS key.
pub struct DeviceCertificateService {
    pool: DbPool,
    signer: Arc<dyn DeviceCertificateSigningKey>,
    clock: Arc<dyn Clock>,
}

impl DeviceCertificateService {
    /// Binds the authoritative database, platform signing key and issue clock.
    pub fn new(
        pool: DbPool,
        signer: Arc<dyn DeviceCertificateSigningKey>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            pool,
            signer,
            clock,
        }
    }

    /// Resolves the presented SDK token and signs a public device certificate.
    pub async fn issue(&self, presented: &str) -> Result<String, JsonApiError> {
        let result = self.issue_for_session(presented).await;
        device_certificate_metrics::record_issue(&result);
        result
    }

    /// Checks current binding authority before obtaining the platform signature.
    async fn issue_for_session(&self, presented: &str) -> Result<String, JsonApiError> {
        let digest = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, presented)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let now = self.clock.now();
        let pool = self.pool.clone();
        let authority = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            DeviceSessionRepository::certificate_authority(&mut conn, &digest, now)
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(|_| unavailable("certificate authority"))?
        .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let binding = authority.binding;
        let user_id = binding
            .user_id
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        if authority.p2p_disabled {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied)
                .with_details(json!({ "reason": "p2p_disabled" })));
        }
        let not_before = now.timestamp();
        let not_after = (not_before + MAX_LIFETIME_SECONDS).min(binding.expires_at.timestamp());
        if not_after <= not_before {
            return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
        }
        let signer_key = self.signer.public_key();
        let verifier =
            VerifyingKey::from_bytes(&signer_key).map_err(|_| unavailable("signing key"))?;
        let mut serial = [0; 16];
        OsRng
            .try_fill_bytes(&mut serial)
            .map_err(|_| unavailable("certificate entropy"))?;
        let public_key = authority
            .public_key
            .try_into()
            .map_err(|_| unavailable("device public key"))?;
        let payload = DeviceCertificatePayload::from_claims(DeviceCertificateClaims {
            version: DEVICE_CERTIFICATE_VERSION,
            serial,
            tenant_ref: PublicIdKind::Tenant.encode(binding.tenant_id.as_u128()),
            host_ref: PublicIdKind::Host.encode(binding.host_app_id.as_u128()),
            device_key_ref: PublicIdKind::DeviceKey.encode(binding.device_key_id.as_u128()),
            user_ref: PublicIdKind::EndUser.encode(user_id.as_u128()),
            public_key,
            not_before,
            not_after,
            kid: signing_key_id(&signer_key),
        })
        .map_err(|_| unavailable("certificate claims"))?;
        let input = payload.signing_input();
        let signature = self
            .signer
            .sign(&input)
            .await
            .map_err(|_| unavailable("certificate signing"))?;
        verifier
            .verify_strict(&input, &Signature::from_bytes(&signature))
            .map_err(|_| unavailable("signing key mismatch"))?;
        let wire = SignedDeviceCertificate { payload, signature }
            .encode()
            .map_err(|_| unavailable("certificate envelope"))?;
        tracing::debug!(tenant_id = %binding.tenant_id, host_app_id = %binding.host_app_id,
            "platform device certificate issued");
        Ok(wire)
    }
}

/// Reports an unavailable dependency without credentials or provider details.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "device certificate issuance unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
