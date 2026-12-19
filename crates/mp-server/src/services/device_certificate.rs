//! Issues a device certificate from a live authenticated SDK session.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use moka::sync::Cache;
use mp_kernel::{
    device_certificate::{
        signing_key_id, DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        VerifiedDeviceCertificate, DEVICE_CERTIFICATE_VERSION, MAX_LIFETIME_SECONDS,
    },
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
};
use rand::{rngs::OsRng, RngCore};
use serde_json::json;
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    monitoring::device_certificate_metrics,
    repository::{
        diesel_impl::{
            device_certificate_status::{self, CertificateAuthorityState, CertificateSubject},
            device_key::DeviceScope,
            device_session::{
                DeviceCertificateAuthority, DeviceSessionBinding, DeviceSessionRepository,
            },
        },
        RepositoryError,
    },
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
        let Some(digest) = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, presented)
        else {
            let result = Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
            device_certificate_metrics::record_issue(&result);
            return result;
        };
        self.issue_and_record(digest, None)
            .await
            .map(|(wire, _)| wire)
    }

    /// Issues an IM certificate with one UTC-boundary recheck for a superseded binding.
    #[cfg(feature = "im")]
    pub(crate) async fn issue_from_digest(
        &self,
        digest: [u8; 32],
        verified_binding: DeviceSessionBinding,
        verified_key: [u8; 32],
    ) -> Result<(String, Option<DateTime<Utc>>), JsonApiError> {
        self.issue_and_record(digest, Some((verified_binding, verified_key)))
            .await
    }

    /// Records the final result once per certificate request.
    async fn issue_and_record(
        &self,
        digest: [u8; 32],
        im_device: Option<(DeviceSessionBinding, [u8; 32])>,
    ) -> Result<(String, Option<DateTime<Utc>>), JsonApiError> {
        let result = self.issue_for_session(digest, im_device).await;
        device_certificate_metrics::record_issue(&result);
        result
    }

    /// Checks current binding authority before obtaining the platform signature.
    async fn issue_for_session(
        &self,
        digest: [u8; 32],
        im_device: Option<(DeviceSessionBinding, [u8; 32])>,
    ) -> Result<(String, Option<DateTime<Utc>>), JsonApiError> {
        let mut now = self.clock.now();
        let (mut authority, mut current) =
            self.read_issue_authority(digest, now, im_device).await?;
        let rechecked = im_device.is_some() && current == CertificateAuthorityState::Superseded;
        if rechecked {
            now = self
                .wait_for_certificate_second(now)
                .await
                .ok_or_else(|| unavailable("recent binding change"))?;
            (authority, current) = self.read_issue_authority(digest, now, im_device).await?;
        }
        let binding = authority.binding;
        let user_id = binding
            .user_id
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        if authority.p2p_disabled {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied)
                .with_details(json!({ "reason": "p2p_disabled" })));
        }
        match current {
            CertificateAuthorityState::Active => {}
            CertificateAuthorityState::Inactive => {
                return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
            }
            CertificateAuthorityState::Superseded => {
                return Err(unavailable("recent binding change"));
            }
        }
        let not_before = now.timestamp();
        let not_after = (not_before + MAX_LIFETIME_SECONDS).min(binding.expires_at.timestamp());
        if not_after <= not_before {
            return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
        }
        let signing_started_at = if rechecked {
            Some(self.confirm_rechecked_time(now, binding.expires_at)?)
        } else {
            None
        };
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
        let rechecked_at = signing_started_at
            .map(|observed| self.confirm_rechecked_time(observed, binding.expires_at))
            .transpose()?;
        tracing::debug!(tenant_id = %binding.tenant_id, host_app_id = %binding.host_app_id,
            "platform device certificate issued");
        Ok((wire, rechecked_at))
    }

    /// Resolves the exact bearer and reads certificate authority at the proposed issuance instant.
    async fn read_issue_authority(
        &self,
        digest: [u8; 32],
        now: DateTime<Utc>,
        im_device: Option<(DeviceSessionBinding, [u8; 32])>,
    ) -> Result<(DeviceCertificateAuthority, CertificateAuthorityState), JsonApiError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let revoked = || JsonApiError::new(ErrorCode::OAuthTokenRevoked);
            let mut conn = pool.get()?;
            let Some(authority) =
                DeviceSessionRepository::certificate_authority(&mut conn, &digest, now)?
            else {
                return Ok(Err(revoked()));
            };
            let binding = authority.binding;
            if let Some((verified_binding, verified_key)) = im_device {
                // The live expiry can change independently of the proven device and account.
                let expected = DeviceSessionBinding {
                    expires_at: binding.expires_at,
                    ..verified_binding
                };
                if binding != expected || authority.public_key.as_slice() != verified_key.as_slice()
                {
                    return Ok(Err(revoked()));
                }
            }
            let current = if let Some(user_id) = binding.user_id.filter(|_| !authority.p2p_disabled)
            {
                let subject = CertificateSubject {
                    scope: DeviceScope {
                        tenant_id: binding.tenant_id,
                        host_app_id: binding.host_app_id,
                    },
                    device_key_id: binding.device_key_id,
                    user_id,
                    public_key: authority.public_key.as_slice().try_into().map_err(|_| {
                        RepositoryError::Validation("device certificate public key".into())
                    })?,
                };
                let not_before = DateTime::from_timestamp(now.timestamp(), 0)
                    .ok_or_else(|| RepositoryError::Internal("invalid issuance time".into()))?;
                device_certificate_status::read(&mut conn, &subject, not_before, now)?
            } else {
                CertificateAuthorityState::Inactive
            };
            Ok(Ok((authority, current)))
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(|_: RepositoryError| unavailable("certificate authority"))?
    }

    /// Waits at most one second and returns only an actual UTC observation past the original second.
    async fn wait_for_certificate_second(&self, original: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let boundary = DateTime::from_timestamp(original.timestamp().checked_add(1)?, 0)?;
        let observed = self.clock.now();
        if observed < original {
            return None;
        }
        if observed < boundary {
            tokio::time::sleep((boundary - observed).to_std().ok()?).await;
        }
        let now = self.clock.now();
        (now >= boundary && now >= observed).then_some(now)
    }

    /// Rejects a regressed clock or expired bearer during a retried issuance.
    fn confirm_rechecked_time(
        &self,
        observed: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Result<DateTime<Utc>, JsonApiError> {
        let now = self.clock.now();
        if now < observed {
            return Err(unavailable("recent binding change"));
        }
        if now >= expires_at {
            return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
        }
        Ok(now)
    }
}

/// Current authorization for a verified device certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceCertificateStatus {
    Valid,
    Revoked,
}

/// Reads current certificate authority without access to signing material.
pub struct DeviceCertificateStatusService {
    pool: DbPool,
    replica: Option<DbPool>,
    clock: Arc<dyn Clock>,
    cache: Cache<DeviceCertificateClaims, CachedCertificateStatus>,
}

const STATUS_TTL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
struct CachedCertificateStatus {
    status: DeviceCertificateStatus,
    checked_at: DateTime<Utc>,
    started: Instant,
}

impl CachedCertificateStatus {
    /// Bounds freshness from before lookup, including any time spent waiting on PostgreSQL.
    fn is_fresh(self, now: DateTime<Utc>) -> bool {
        self.started.elapsed() < STATUS_TTL
            && (now - self.checked_at)
                .to_std()
                .is_ok_and(|age| age < STATUS_TTL)
    }
}

impl DeviceCertificateStatusService {
    /// Selects the authority database and the clock used for live status.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            replica: None,
            clock,
            cache: Cache::builder()
                .max_capacity(16_384)
                .time_to_live(STATUS_TTL)
                .build(),
        }
    }

    /// Selects a standby of the same primary for online verification reads.
    pub fn with_read_replica(mut self, replica: DbPool) -> Self {
        self.replica = Some(replica);
        self
    }

    /// Resolves online status for a certificate with an already authenticated signature.
    pub async fn status(
        &self,
        certificate: &VerifiedDeviceCertificate<'_>,
    ) -> Result<DeviceCertificateStatus, JsonApiError> {
        let status = self.read_status(certificate.claims(), false).await?;
        if status == DeviceCertificateStatus::Revoked {
            device_certificate_metrics::record_revoked_hit();
        }
        Ok(status)
    }

    /// Checks the primary for exact signed claims before forwarding a call signal.
    pub async fn status_from_primary(
        &self,
        certificate: &VerifiedDeviceCertificate<'_>,
    ) -> Result<DeviceCertificateStatus, JsonApiError> {
        let status = self.read_status(certificate.claims(), true).await?;
        if status == DeviceCertificateStatus::Revoked {
            device_certificate_metrics::record_revoked_hit();
        }
        Ok(status)
    }

    /// Reuses a recent answer for these exact signed claims and refreshes older answers.
    async fn read_status(
        &self,
        claims: &DeviceCertificateClaims,
        primary_only: bool,
    ) -> Result<DeviceCertificateStatus, JsonApiError> {
        let now = self.clock.now();
        if now.timestamp() > claims.not_after {
            return Ok(DeviceCertificateStatus::Revoked);
        }
        if !primary_only {
            if let Some(hit) = self.cache.get(claims).filter(|hit| hit.is_fresh(now)) {
                return Ok(hit.status);
            }
        }
        let started = Instant::now();
        let subject = certificate_subject(claims).ok_or_else(|| unavailable("subject"))?;
        let not_before = DateTime::from_timestamp(claims.not_before, 0)
            .ok_or_else(|| unavailable("certificate time"))?;
        let pool = self.pool.clone();
        let replica = if primary_only {
            None
        } else {
            self.replica.clone()
        };
        let state = tokio::task::spawn_blocking(move || {
            device_certificate_status::read_with_replica(
                &pool,
                replica.as_ref(),
                &subject,
                not_before,
                now,
            )
        })
        .await
        .map_err(|_| unavailable("status task"))?
        .map_err(|_: RepositoryError| unavailable("status lookup"))?;
        let finished = self.clock.now();
        if finished.timestamp() > claims.not_after {
            return Ok(DeviceCertificateStatus::Revoked);
        }
        let observation = CachedCertificateStatus {
            status: if state == CertificateAuthorityState::Active {
                DeviceCertificateStatus::Valid
            } else {
                DeviceCertificateStatus::Revoked
            },
            checked_at: now,
            started,
        };
        if !observation.is_fresh(finished) {
            return Err(unavailable("status freshness"));
        }
        if primary_only {
            return Ok(observation.status);
        }
        let entry = self.cache.entry(claims.clone()).or_insert_with_if(
            || observation,
            |previous| previous.started < started || !previous.is_fresh(finished),
        );
        Ok(entry.into_value().status)
    }
}

/// Decodes the canonical public identifiers authenticated by the certificate signature.
pub(crate) fn certificate_subject(claims: &DeviceCertificateClaims) -> Option<CertificateSubject> {
    let tenant = PublicIdKind::Tenant.decode(&claims.tenant_ref)?;
    let host = PublicIdKind::Host.decode(&claims.host_ref)?;
    let device = PublicIdKind::DeviceKey.decode(&claims.device_key_ref)?;
    let user = PublicIdKind::EndUser.decode(&claims.user_ref)?;
    Some(CertificateSubject {
        scope: DeviceScope {
            tenant_id: Uuid::from_u128(tenant),
            host_app_id: Uuid::from_u128(host),
        },
        device_key_id: Uuid::from_u128(device),
        user_id: Uuid::from_u128(user),
        public_key: claims.public_key,
    })
}

/// Reports an unavailable dependency without credentials or provider details.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "device certificate dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
