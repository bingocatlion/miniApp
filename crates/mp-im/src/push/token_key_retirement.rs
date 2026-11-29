//! Fail-closed authorization gate for device-token envelope-key retirement.

use super::endpoint_contract::{DeviceTokenEndpointKeyVersionScope, DeviceTokenKeyRetirementAudit};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use thiserror::Error;
use uuid::Uuid;

/// Opaque writer-freeze fence for one envelope key version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenWriterFreeze {
    pub key_version: u32,
    pub generation: u64,
    pub started_at: DateTime<Utc>,
}

/// Authorization evidence accepted by a later protected provider mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenKeyRetirementAuthorization {
    pub(crate) scope: DeviceTokenEndpointKeyVersionScope,
    pub(crate) audit_event_id: Uuid,
    pub(crate) freeze_generation: u64,
}

/// Errors at the internal retirement authorization boundary.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeviceTokenKeyRetirementError {
    #[error("device-token key version must be positive")]
    InvalidKeyVersion,
    #[error("device-token writer freeze is stale or missing")]
    StaleWriterFreeze,
    #[error("device-token retirement proof is stale or outside the writer freeze")]
    StaleProof,
    #[error("device-token retirement proof has endpoint references")]
    ReferencesRemain,
}

/// Node-local freeze registry used as the authorization half of the provider control plane.
#[derive(Debug, Default)]
pub struct DeviceTokenKeyRetirementControlPlane {
    next_generation: AtomicU64,
    frozen: Mutex<BTreeMap<u32, DeviceTokenWriterFreeze>>,
}

impl DeviceTokenKeyRetirementControlPlane {
    /// Freeze new writers for one key version and return its monotonic fence.
    pub fn freeze_writers(
        &self,
        key_version: u32,
    ) -> Result<DeviceTokenWriterFreeze, DeviceTokenKeyRetirementError> {
        if key_version == 0 {
            return Err(DeviceTokenKeyRetirementError::InvalidKeyVersion);
        }
        let previous_generation = self
            .next_generation
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(1)
            })
            .map_err(|_| DeviceTokenKeyRetirementError::StaleWriterFreeze)?;
        let generation = previous_generation
            .checked_add(1)
            .ok_or(DeviceTokenKeyRetirementError::StaleWriterFreeze)?;
        let freeze = DeviceTokenWriterFreeze {
            key_version,
            generation,
            started_at: Utc::now(),
        };
        let mut frozen = self
            .frozen
            .lock()
            .map_err(|_| DeviceTokenKeyRetirementError::StaleWriterFreeze)?;
        frozen.insert(key_version, freeze.clone());
        log::debug!(
            "device-token retirement writer freeze acquired: key_version={}, generation={}",
            key_version,
            freeze.generation
        );
        Ok(freeze)
    }

    /// Accept a durable empty-reference proof only while its exact freeze remains active.
    pub fn authorize_retirement(
        &self,
        freeze: &DeviceTokenWriterFreeze,
        audit: &DeviceTokenKeyRetirementAudit,
    ) -> Result<DeviceTokenKeyRetirementAuthorization, DeviceTokenKeyRetirementError> {
        if freeze.key_version == 0
            || audit.scope.validate().is_err()
            || audit.scope.key_version != freeze.key_version
        {
            return Err(DeviceTokenKeyRetirementError::StaleWriterFreeze);
        }
        if audit.reference_count != 0 {
            return Err(DeviceTokenKeyRetirementError::ReferencesRemain);
        }
        if audit.created_at < freeze.started_at {
            return Err(DeviceTokenKeyRetirementError::StaleProof);
        }
        let frozen = self
            .frozen
            .lock()
            .map_err(|_| DeviceTokenKeyRetirementError::StaleWriterFreeze)?;
        let Some(active) = frozen.get(&freeze.key_version) else {
            return Err(DeviceTokenKeyRetirementError::StaleWriterFreeze);
        };
        if active != freeze {
            return Err(DeviceTokenKeyRetirementError::StaleWriterFreeze);
        }
        Ok(DeviceTokenKeyRetirementAuthorization {
            scope: audit.scope,
            audit_event_id: audit.event_id,
            freeze_generation: freeze.generation,
        })
    }

    /// Release a freeze with an exact generation compare-and-swap.
    pub fn release_writers(&self, freeze: &DeviceTokenWriterFreeze) -> bool {
        let Ok(mut frozen) = self.frozen.lock() else {
            return false;
        };
        if frozen.get(&freeze.key_version) == Some(freeze) {
            frozen.remove(&freeze.key_version);
            log::debug!(
                "device-token retirement writer freeze released: key_version={}, generation={}",
                freeze.key_version,
                freeze.generation
            );
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn scope(key_version: u32) -> DeviceTokenEndpointKeyVersionScope {
        DeviceTokenEndpointKeyVersionScope {
            tenant_id: Uuid::from_u128(1),
            app_id: 7,
            key_version,
        }
    }

    fn audit(
        scope: DeviceTokenEndpointKeyVersionScope,
        created_at: DateTime<Utc>,
    ) -> DeviceTokenKeyRetirementAudit {
        DeviceTokenKeyRetirementAudit {
            event_id: Uuid::from_u128(2),
            scope,
            reference_count: 0,
            created_at,
        }
    }

    #[test]
    fn retirement_requires_a_fresh_freeze_and_zero_reference_proof() {
        let control_plane = DeviceTokenKeyRetirementControlPlane::default();
        let freeze = control_plane
            .freeze_writers(7)
            .expect("freeze should succeed");
        assert_eq!(freeze.generation, 1);
        let evidence = audit(scope(7), freeze.started_at + Duration::milliseconds(1));

        let authorization = control_plane
            .authorize_retirement(&freeze, &evidence)
            .expect("fresh empty proof should authorize");

        assert_eq!(authorization.audit_event_id, evidence.event_id);
        assert_eq!(authorization.freeze_generation, freeze.generation);
        assert!(control_plane.release_writers(&freeze));
    }

    #[test]
    fn stale_proof_and_stale_freeze_are_rejected() {
        let control_plane = DeviceTokenKeyRetirementControlPlane::default();
        let first = control_plane.freeze_writers(7).expect("first freeze");
        let stale = audit(scope(7), first.started_at - Duration::milliseconds(1));
        assert_eq!(
            control_plane.authorize_retirement(&first, &stale),
            Err(DeviceTokenKeyRetirementError::StaleProof)
        );

        let second = control_plane.freeze_writers(7).expect("second freeze");
        let evidence = audit(scope(7), second.started_at + Duration::milliseconds(1));
        assert_eq!(
            control_plane.authorize_retirement(&first, &evidence),
            Err(DeviceTokenKeyRetirementError::StaleWriterFreeze)
        );
        assert!(!control_plane.release_writers(&first));
        assert!(control_plane.release_writers(&second));
    }

    #[test]
    fn references_and_invalid_versions_fail_closed() {
        let control_plane = DeviceTokenKeyRetirementControlPlane::default();
        assert_eq!(
            control_plane.freeze_writers(0),
            Err(DeviceTokenKeyRetirementError::InvalidKeyVersion)
        );
        let freeze = control_plane
            .freeze_writers(7)
            .expect("freeze should succeed");
        let mut evidence = audit(scope(7), freeze.started_at + Duration::milliseconds(1));
        evidence.reference_count = 1;
        assert_eq!(
            control_plane.authorize_retirement(&freeze, &evidence),
            Err(DeviceTokenKeyRetirementError::ReferencesRemain)
        );
    }
}
