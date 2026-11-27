//! Authoritative device-token endpoint and owner aggregate contract.
//!
//! This is separate from the legacy per-user delivery-token repository. The
//! public Account RPC identifies a physical endpoint first, then mutates its
//! owner relations under a compare-and-set version and emits an invalidation
//! intent in the same native transaction.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::time::Duration;
use uuid::Uuid;

use super::RepositoryError;

/// Physical endpoint identity. Raw token material is never part of this key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DeviceTokenEndpointKey {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub token_type: i32,
    pub app_sandbox: bool,
    pub token_hash: String,
}

impl DeviceTokenEndpointKey {
    /// Validate the immutable endpoint identity before persistence.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".into());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".into());
        }
        if self.token_type <= 0 {
            return Err("token_type must be positive".into());
        }
        if self.token_hash.trim().is_empty() {
            return Err("token_hash must not be empty".into());
        }
        Ok(())
    }
}

/// One server-verified user/device relation owning an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DeviceTokenOwnerRelation {
    pub user_id: i64,
    pub device_id: i64,
}

/// Complete server-verified owner scope used to resolve delivery endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceTokenEndpointOwnerScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub owner: DeviceTokenOwnerRelation,
}

impl DeviceTokenEndpointOwnerScope {
    /// Validate the complete owner lookup scope before querying a native index.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".into());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".into());
        }
        self.owner.validate()
    }
}

/// Complete tenant/app scope used to resolve endpoints referencing one envelope key version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceTokenEndpointKeyVersionScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub key_version: u32,
}

/// Durable proof that a tenant/app key version had no endpoint references.
///
/// The row is intentionally opaque and contains no endpoint material. It is
/// the only evidence the retirement control plane may use before retiring a
/// protected provider key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTokenKeyRetirementAudit {
    pub event_id: Uuid,
    pub scope: DeviceTokenEndpointKeyVersionScope,
    pub reference_count: u64,
    pub created_at: DateTime<Utc>,
}

/// Durable writer-freeze fence shared by every endpoint writer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTokenKeyRetirementFreeze {
    pub scope: DeviceTokenEndpointKeyVersionScope,
    pub generation: u64,
    pub owner: String,
    pub started_at: DateTime<Utc>,
}

impl DeviceTokenKeyRetirementFreeze {
    /// Validate the persisted freeze before using it as a writer fence.
    pub fn validate(&self) -> Result<(), String> {
        self.scope.validate()?;
        if self.generation == 0 {
            return Err("freeze generation must be positive".into());
        }
        if self.owner.trim().is_empty() || self.owner.len() > 255 {
            return Err("freeze owner must be 1..=255 bytes".into());
        }
        Ok(())
    }
}

impl DeviceTokenEndpointKeyVersionScope {
    /// Validate a version lookup before querying its native reference index.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".into());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".into());
        }
        if self.key_version == 0 {
            return Err("key_version must be positive".into());
        }
        Ok(())
    }
}

impl DeviceTokenOwnerRelation {
    /// Validate a relation supplied by the authenticated authority.
    pub fn validate(&self) -> Result<(), String> {
        if self.user_id <= 0 {
            return Err("owner user_id must be positive".into());
        }
        if self.device_id <= 0 {
            return Err("owner device_id must be positive".into());
        }
        Ok(())
    }
}

/// Encrypted endpoint material and the complete requested owner snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterDeviceTokenEndpoint {
    pub key: DeviceTokenEndpointKey,
    pub encrypted_token: Vec<u8>,
    pub token_key_version: u32,
    pub encrypted_secret: Option<Vec<u8>>,
    pub secret_key_version: Option<u32>,
    pub no_muted: bool,
    pub caller: DeviceTokenOwnerRelation,
    pub owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
    pub expected_version: Option<u64>,
}

/// Version-fenced replacement of endpoint envelope material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReencryptDeviceTokenEndpoint {
    pub key: DeviceTokenEndpointKey,
    pub expected_version: u64,
    pub expected_token_key_version: u32,
    pub expected_secret_key_version: Option<u32>,
    pub encrypted_token: Vec<u8>,
    pub token_key_version: u32,
    pub encrypted_secret: Option<Vec<u8>>,
    pub secret_key_version: Option<u32>,
}

impl ReencryptDeviceTokenEndpoint {
    /// Validate the immutable key, CAS fence, and independently versioned material.
    pub fn validate(&self) -> Result<(), String> {
        self.key.validate()?;
        if self.expected_version == 0 {
            return Err("expected_version must be positive".into());
        }
        if self.expected_token_key_version == 0 {
            return Err("expected_token_key_version must be positive".into());
        }
        if self.expected_secret_key_version == Some(0) {
            return Err("expected_secret_key_version must be positive".into());
        }
        if self.encrypted_token.is_empty() {
            return Err("encrypted_token must not be empty".into());
        }
        if self.token_key_version == 0 {
            return Err("token_key_version must be positive".into());
        }
        if self.encrypted_secret.as_ref().is_some_and(Vec::is_empty) {
            return Err("encrypted_secret must not be empty".into());
        }
        if self.encrypted_secret.is_some() != self.secret_key_version.is_some() {
            return Err("encrypted_secret and secret_key_version must agree".into());
        }
        if self.secret_key_version == Some(0) {
            return Err("secret_key_version must be positive".into());
        }
        Ok(())
    }
}

impl RegisterDeviceTokenEndpoint {
    /// Validate bytes and ownership before entering a native transaction.
    pub fn validate(&self) -> Result<(), String> {
        self.key.validate()?;
        if self.encrypted_token.is_empty() {
            return Err("encrypted_token must not be empty".into());
        }
        if self.token_key_version == 0 {
            return Err("token_key_version must be positive".into());
        }
        if self.encrypted_secret.as_ref().is_some_and(Vec::is_empty) {
            return Err("encrypted_secret must not be empty".into());
        }
        if self.encrypted_secret.is_some() != self.secret_key_version.is_some() {
            return Err("encrypted_secret and secret_key_version must agree".into());
        }
        if self.secret_key_version == Some(0) {
            return Err("secret_key_version must be positive".into());
        }
        self.caller.validate()?;
        if !self.owner_snapshot.contains(&self.caller) {
            return Err("owner snapshot must contain caller relation".into());
        }
        if self.owner_snapshot.is_empty() {
            return Err("owner snapshot must not be empty".into());
        }
        for owner in &self.owner_snapshot {
            owner.validate()?;
        }
        Ok(())
    }
}

/// Persisted endpoint aggregate after an atomic mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTokenEndpoint {
    pub key: DeviceTokenEndpointKey,
    pub encrypted_token: Vec<u8>,
    pub token_key_version: u32,
    pub encrypted_secret: Option<Vec<u8>>,
    pub secret_key_version: Option<u32>,
    pub no_muted: bool,
    pub owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
    pub version: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Durable internal invalidation intent written with endpoint mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenEndpointOutboxEntity {
    pub event_id: Uuid,
    pub key: DeviceTokenEndpointKey,
    pub version: u64,
    pub kind: DeviceTokenEndpointOutboxKind,
    pub status: DeviceTokenEndpointOutboxStatus,
    pub retry_count: u32,
    pub next_attempt_at: DateTime<Utc>,
    pub lease_owner: Option<String>,
    pub lease_token: Option<Uuid>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

impl DeviceTokenEndpointOutboxEntity {
    /// Build a newly persisted, retryable invalidation intent.
    pub(crate) fn pending(
        event_id: Uuid,
        key: DeviceTokenEndpointKey,
        version: u64,
        kind: DeviceTokenEndpointOutboxKind,
        created_at: DateTime<Utc>,
    ) -> Self {
        Self {
            event_id,
            key,
            version,
            kind,
            status: DeviceTokenEndpointOutboxStatus::Pending,
            retry_count: 0,
            next_attempt_at: created_at,
            lease_owner: None,
            lease_token: None,
            lease_expires_at: None,
            last_error: None,
            created_at,
            delivered_at: None,
        }
    }
}

/// Delivery state for a device-token endpoint invalidation intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceTokenEndpointOutboxStatus {
    Pending,
    Leased,
    Delivered,
}

impl DeviceTokenEndpointOutboxStatus {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Leased => "leased",
            Self::Delivered => "delivered",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, RepositoryError> {
        match value {
            "pending" => Ok(Self::Pending),
            "leased" => Ok(Self::Leased),
            "delivered" => Ok(Self::Delivered),
            _ => Err(RepositoryError::Serialization(format!(
                "unknown device-token endpoint outbox status: {value}"
            ))),
        }
    }
}

/// Endpoint changes that consumers can apply to local delivery state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTokenEndpointOutboxKind {
    Registered,
    OwnerSetReplaced,
    OwnerRemoved,
    EndpointRemoved,
    Reencrypted,
}

/// Native persistence contract for the public device-token RPC aggregate.
#[async_trait]
pub trait DeviceTokenEndpointRepository: Send + Sync {
    /// Register or replace an endpoint under an atomic version/CAS mutation.
    async fn register(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, RepositoryError>;

    /// Registers the current token for one authenticated device and provider environment.
    async fn register_for_device(
        &self,
        _request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, RepositoryError> {
        Err(RepositoryError::Configuration(
            "atomic device-token replacement is unavailable for this database backend".into(),
        ))
    }

    /// Replace opaque endpoint material under endpoint and material-version fences.
    async fn reencrypt(
        &self,
        _request: ReencryptDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token endpoint re-encryption is unavailable for this database backend".into(),
        ))
    }

    /// Remove only the caller relation after validating the owner snapshot.
    async fn unregister(
        &self,
        key: &DeviceTokenEndpointKey,
        caller: DeviceTokenOwnerRelation,
        owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
        expected_version: Option<u64>,
    ) -> Result<bool, RepositoryError>;

    /// Read one physical endpoint by its complete tenant/app identity.
    async fn find(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, RepositoryError>;

    /// Resolve physical endpoints through a complete owner scope without a scan.
    async fn list_for_owner(
        &self,
        _scope: &DeviceTokenEndpointOwnerScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token endpoint owner lookup is unavailable for this database backend".into(),
        ))
    }

    /// Resolve endpoints through a tenant/app-scoped envelope-key reference index.
    async fn list_for_key_version(
        &self,
        _scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token endpoint key-version lookup is unavailable for this database backend"
                .into(),
        ))
    }

    /// Atomically persist an empty-reference proof for a key version.
    ///
    /// Backends must verify the indexed reference set inside their native
    /// transaction before appending the audit row. Implementations that do not
    /// provide that boundary fail closed rather than accepting a caller-made
    /// empty result.
    async fn record_empty_key_version_proof(
        &self,
        _scope: &DeviceTokenEndpointKeyVersionScope,
        _now: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementAudit, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token key retirement audit is unavailable for this database backend".into(),
        ))
    }

    /// Read durable empty-reference proofs for restart/readback verification.
    async fn list_key_retirement_audits(
        &self,
        _scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenKeyRetirementAudit>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token key retirement audit lookup is unavailable for this database backend"
                .into(),
        ))
    }

    /// Atomically install a durable writer freeze and return its new generation.
    async fn acquire_key_retirement_freeze(
        &self,
        _scope: &DeviceTokenEndpointKeyVersionScope,
        _owner: &str,
        _started_at: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementFreeze, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token key retirement writer freeze is unavailable for this database backend"
                .into(),
        ))
    }

    /// Release only the exact durable freeze generation and owner.
    async fn release_key_retirement_freeze(
        &self,
        _freeze: &DeviceTokenKeyRetirementFreeze,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token key retirement writer freeze is unavailable for this database backend"
                .into(),
        ))
    }

    /// Read mutation intents that were committed with endpoint changes.
    async fn list_outbox(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError>;

    /// Atomically claim pending or expired endpoint invalidation intents.
    async fn claim_due(
        &self,
        _lease_owner: &str,
        _now: DateTime<Utc>,
        _lease_duration: Duration,
        _limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token endpoint outbox leasing is unavailable for this database backend".into(),
        ))
    }

    /// Return a failed delivery to the pending queue with a retry deadline.
    async fn mark_delivery_failed(
        &self,
        _event_id: Uuid,
        _lease_owner: &str,
        _lease_token: &str,
        _error: &str,
        _next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token endpoint outbox leasing is unavailable for this database backend".into(),
        ))
    }

    /// Acknowledge a successfully published invalidation intent.
    async fn mark_delivered(
        &self,
        _event_id: Uuid,
        _lease_owner: &str,
        _lease_token: &str,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "device-token endpoint outbox leasing is unavailable for this database backend".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct InMemoryEndpointRepository {
        endpoints: Mutex<Vec<DeviceTokenEndpoint>>,
        outbox: Mutex<Vec<DeviceTokenEndpointOutboxEntity>>,
        audits: Mutex<Vec<DeviceTokenKeyRetirementAudit>>,
    }

    #[async_trait]
    impl DeviceTokenEndpointRepository for InMemoryEndpointRepository {
        async fn register(
            &self,
            request: RegisterDeviceTokenEndpoint,
        ) -> Result<DeviceTokenEndpoint, RepositoryError> {
            request.validate().map_err(RepositoryError::Validation)?;
            let mut endpoints = self.endpoints.lock().map_err(|_| {
                RepositoryError::Internal("endpoint repository lock poisoned".into())
            })?;
            let existing_index = endpoints
                .iter()
                .position(|endpoint| endpoint.key == request.key);
            if let Some(index) = existing_index {
                let endpoint = &endpoints[index];
                if request
                    .expected_version
                    .is_some_and(|version| version != endpoint.version)
                {
                    return Err(RepositoryError::Validation(
                        "endpoint version conflict".into(),
                    ));
                }
                if endpoint.encrypted_token == request.encrypted_token
                    && endpoint.token_key_version == request.token_key_version
                    && endpoint.encrypted_secret == request.encrypted_secret
                    && endpoint.secret_key_version == request.secret_key_version
                    && endpoint.no_muted == request.no_muted
                    && endpoint.owner_snapshot == request.owner_snapshot
                {
                    return Ok(endpoint.clone());
                }
            }

            let now = Utc::now();
            let key = request.key.clone();
            let version =
                existing_index.map_or(1, |index| endpoints[index].version.saturating_add(1));
            let created_at = existing_index.map_or(now, |index| endpoints[index].created_at);
            let kind = if existing_index.is_some() {
                DeviceTokenEndpointOutboxKind::OwnerSetReplaced
            } else {
                DeviceTokenEndpointOutboxKind::Registered
            };
            let endpoint = DeviceTokenEndpoint {
                key,
                encrypted_token: request.encrypted_token,
                token_key_version: request.token_key_version,
                encrypted_secret: request.encrypted_secret,
                secret_key_version: request.secret_key_version,
                no_muted: request.no_muted,
                owner_snapshot: request.owner_snapshot,
                version,
                created_at,
                updated_at: now,
            };
            if let Some(existing) = endpoints
                .iter_mut()
                .find(|existing| existing.key == endpoint.key)
            {
                *existing = endpoint.clone();
            } else {
                endpoints.push(endpoint.clone());
            }
            drop(endpoints);
            self.outbox
                .lock()
                .map_err(|_| RepositoryError::Internal("endpoint outbox lock poisoned".into()))?
                .push(DeviceTokenEndpointOutboxEntity::pending(
                    Uuid::new_v4(),
                    endpoint.key.clone(),
                    endpoint.version,
                    kind,
                    endpoint.updated_at,
                ));
            Ok(endpoint)
        }

        async fn reencrypt(
            &self,
            request: ReencryptDeviceTokenEndpoint,
        ) -> Result<DeviceTokenEndpoint, RepositoryError> {
            request.validate().map_err(RepositoryError::Validation)?;
            let mut endpoints = self.endpoints.lock().map_err(|_| {
                RepositoryError::Internal("endpoint repository lock poisoned".into())
            })?;
            let Some(endpoint) = endpoints
                .iter_mut()
                .find(|endpoint| endpoint.key == request.key)
            else {
                return Err(RepositoryError::NotFound(
                    "device-token endpoint was not found".into(),
                ));
            };
            if endpoint.version != request.expected_version
                || endpoint.token_key_version != request.expected_token_key_version
                || endpoint.secret_key_version != request.expected_secret_key_version
            {
                return Err(RepositoryError::Validation(
                    "endpoint or material version conflict".into(),
                ));
            }
            endpoint.encrypted_token = request.encrypted_token;
            endpoint.token_key_version = request.token_key_version;
            endpoint.encrypted_secret = request.encrypted_secret;
            endpoint.secret_key_version = request.secret_key_version;
            endpoint.version = endpoint
                .version
                .checked_add(1)
                .ok_or_else(|| RepositoryError::Internal("endpoint version overflow".into()))?;
            endpoint.updated_at = Utc::now();
            let updated = endpoint.clone();
            drop(endpoints);
            self.outbox
                .lock()
                .map_err(|_| RepositoryError::Internal("endpoint outbox lock poisoned".into()))?
                .push(DeviceTokenEndpointOutboxEntity::pending(
                    Uuid::new_v4(),
                    updated.key.clone(),
                    updated.version,
                    DeviceTokenEndpointOutboxKind::Reencrypted,
                    updated.updated_at,
                ));
            Ok(updated)
        }

        async fn unregister(
            &self,
            key: &DeviceTokenEndpointKey,
            caller: DeviceTokenOwnerRelation,
            owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
            expected_version: Option<u64>,
        ) -> Result<bool, RepositoryError> {
            key.validate().map_err(RepositoryError::Validation)?;
            caller.validate().map_err(RepositoryError::Validation)?;
            if owner_snapshot.is_empty() || !owner_snapshot.contains(&caller) {
                return Err(RepositoryError::Validation(
                    "owner snapshot must contain caller relation".into(),
                ));
            }
            for owner in &owner_snapshot {
                owner.validate().map_err(RepositoryError::Validation)?;
            }

            let mut endpoints = self.endpoints.lock().map_err(|_| {
                RepositoryError::Internal("endpoint repository lock poisoned".into())
            })?;
            let Some(index) = endpoints.iter().position(|endpoint| endpoint.key == *key) else {
                return Ok(false);
            };
            let endpoint = &endpoints[index];
            if expected_version.is_some_and(|version| version != endpoint.version) {
                return Err(RepositoryError::Validation(
                    "endpoint version conflict".into(),
                ));
            }
            if !endpoint.owner_snapshot.contains(&caller) {
                return Ok(false);
            }
            if endpoint.owner_snapshot != owner_snapshot {
                return Err(RepositoryError::Validation(
                    "owner snapshot conflict".into(),
                ));
            }

            let mut outbox = self
                .outbox
                .lock()
                .map_err(|_| RepositoryError::Internal("endpoint outbox lock poisoned".into()))?;
            let now = Utc::now();
            let version = endpoint.version.saturating_add(1);
            let mut owners = endpoint.owner_snapshot.clone();
            owners.remove(&caller);
            let kind = if owners.is_empty() {
                endpoints.remove(index);
                DeviceTokenEndpointOutboxKind::EndpointRemoved
            } else {
                let mut updated = endpoint.clone();
                updated.owner_snapshot = owners;
                updated.version = version;
                updated.updated_at = now;
                endpoints[index] = updated;
                DeviceTokenEndpointOutboxKind::OwnerRemoved
            };
            outbox.push(DeviceTokenEndpointOutboxEntity::pending(
                Uuid::new_v4(),
                key.clone(),
                version,
                kind,
                now,
            ));
            Ok(true)
        }

        async fn find(
            &self,
            key: &DeviceTokenEndpointKey,
        ) -> Result<Option<DeviceTokenEndpoint>, RepositoryError> {
            key.validate().map_err(RepositoryError::Validation)?;
            let endpoints = self.endpoints.lock().map_err(|_| {
                RepositoryError::Internal("endpoint repository lock poisoned".into())
            })?;
            Ok(endpoints
                .iter()
                .find(|endpoint| endpoint.key == *key)
                .cloned())
        }

        async fn list_for_owner(
            &self,
            scope: &DeviceTokenEndpointOwnerScope,
        ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
            scope.validate().map_err(RepositoryError::Validation)?;
            let endpoints = self.endpoints.lock().map_err(|_| {
                RepositoryError::Internal("endpoint repository lock poisoned".into())
            })?;
            Ok(endpoints
                .iter()
                .filter(|endpoint| {
                    endpoint.key.tenant_id == scope.tenant_id
                        && endpoint.key.app_id == scope.app_id
                        && endpoint.owner_snapshot.contains(&scope.owner)
                })
                .cloned()
                .collect())
        }

        async fn list_for_key_version(
            &self,
            scope: &DeviceTokenEndpointKeyVersionScope,
        ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
            scope.validate().map_err(RepositoryError::Validation)?;
            let endpoints = self.endpoints.lock().map_err(|_| {
                RepositoryError::Internal("endpoint repository lock poisoned".into())
            })?;
            Ok(endpoints
                .iter()
                .filter(|endpoint| {
                    endpoint.key.tenant_id == scope.tenant_id
                        && endpoint.key.app_id == scope.app_id
                        && (endpoint.token_key_version == scope.key_version
                            || endpoint.secret_key_version == Some(scope.key_version))
                })
                .cloned()
                .collect())
        }

        async fn record_empty_key_version_proof(
            &self,
            scope: &DeviceTokenEndpointKeyVersionScope,
            now: DateTime<Utc>,
        ) -> Result<DeviceTokenKeyRetirementAudit, RepositoryError> {
            scope.validate().map_err(RepositoryError::Validation)?;
            let endpoints = self.endpoints.lock().map_err(|_| {
                RepositoryError::Internal("endpoint repository lock poisoned".into())
            })?;
            if endpoints.iter().any(|endpoint| {
                endpoint.key.tenant_id == scope.tenant_id
                    && endpoint.key.app_id == scope.app_id
                    && (endpoint.token_key_version == scope.key_version
                        || endpoint.secret_key_version == Some(scope.key_version))
            }) {
                return Err(RepositoryError::Validation(
                    "device-token key version still has endpoint references".into(),
                ));
            }
            drop(endpoints);
            let audit = DeviceTokenKeyRetirementAudit {
                event_id: Uuid::new_v4(),
                scope: *scope,
                reference_count: 0,
                created_at: now,
            };
            self.audits
                .lock()
                .map_err(|_| RepositoryError::Internal("retirement audit lock poisoned".into()))?
                .push(audit.clone());
            Ok(audit)
        }

        async fn list_key_retirement_audits(
            &self,
            scope: &DeviceTokenEndpointKeyVersionScope,
        ) -> Result<Vec<DeviceTokenKeyRetirementAudit>, RepositoryError> {
            scope.validate().map_err(RepositoryError::Validation)?;
            Ok(self
                .audits
                .lock()
                .map_err(|_| RepositoryError::Internal("retirement audit lock poisoned".into()))?
                .iter()
                .filter(|audit| audit.scope == *scope)
                .cloned()
                .collect())
        }

        async fn list_outbox(
            &self,
            key: &DeviceTokenEndpointKey,
        ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
            key.validate().map_err(RepositoryError::Validation)?;
            let outbox = self
                .outbox
                .lock()
                .map_err(|_| RepositoryError::Internal("endpoint outbox lock poisoned".into()))?;
            Ok(outbox
                .iter()
                .filter(|event| event.key == *key)
                .cloned()
                .collect())
        }
    }

    fn request(owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>) -> RegisterDeviceTokenEndpoint {
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        RegisterDeviceTokenEndpoint {
            key: DeviceTokenEndpointKey {
                tenant_id: Uuid::new_v4(),
                app_id: 17,
                token_type: 2,
                app_sandbox: false,
                token_hash: "hash-a".into(),
            },
            encrypted_token: vec![1, 2, 3],
            token_key_version: 7,
            encrypted_secret: None,
            secret_key_version: None,
            no_muted: true,
            caller,
            owner_snapshot,
            expected_version: None,
        }
    }

    #[tokio::test]
    async fn physical_endpoint_key_is_unique_and_returns_one_versioned_aggregate() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let first = request(BTreeSet::from([caller]));
        let key = first.key.clone();
        let first_result = repository.register(first).await;
        assert!(
            first_result.is_ok(),
            "first endpoint registration must persist"
        );

        let mut second = request(BTreeSet::from([caller]));
        second.key = key.clone();
        second.expected_version = Some(1);
        let second_result = repository.register(second).await;
        assert!(
            second_result.is_ok(),
            "same physical endpoint must be idempotent"
        );
        assert_eq!(repository.find(&key).await.unwrap().unwrap().version, 1);
    }

    #[tokio::test]
    async fn should_reencrypt_when_expected_endpoint_and_material_versions_match() {
        // given
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let initial = repository
            .register(request(BTreeSet::from([caller])))
            .await
            .expect("initial endpoint");

        // when
        let updated = repository
            .reencrypt(ReencryptDeviceTokenEndpoint {
                key: initial.key.clone(),
                expected_version: initial.version,
                expected_token_key_version: initial.token_key_version,
                expected_secret_key_version: initial.secret_key_version,
                encrypted_token: vec![9, 8, 7],
                token_key_version: 12,
                encrypted_secret: None,
                secret_key_version: None,
            })
            .await
            .expect("reencryption");

        // then
        assert_eq!(updated.version, initial.version + 1);
        assert_eq!(updated.encrypted_token, vec![9, 8, 7]);
        assert_eq!(updated.token_key_version, 12);
        assert_eq!(updated.encrypted_secret, None);
        assert_eq!(updated.secret_key_version, None);
        assert_eq!(
            repository.list_outbox(&initial.key).await.unwrap()[1].kind,
            DeviceTokenEndpointOutboxKind::Reencrypted
        );
    }

    #[tokio::test]
    async fn registration_replaces_owner_set_and_increments_version() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let second_owner = DeviceTokenOwnerRelation {
            user_id: 8,
            device_id: 11,
        };
        let first = request(BTreeSet::from([caller]));
        let key = first.key.clone();
        repository.register(first).await.unwrap();

        let mut replacement = request(BTreeSet::from([caller, second_owner]));
        replacement.key = key.clone();
        replacement.expected_version = Some(1);
        let result = repository.register(replacement).await.unwrap();

        assert_eq!(result.version, 2);
        assert_eq!(
            result.owner_snapshot,
            BTreeSet::from([caller, second_owner])
        );
        assert_eq!(repository.list_outbox(&key).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn owner_lookup_returns_only_endpoints_for_exact_tenant_app_user_and_device() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let first = request(BTreeSet::from([caller]));
        let scope = DeviceTokenEndpointOwnerScope {
            tenant_id: first.key.tenant_id,
            app_id: first.key.app_id,
            owner: caller,
        };
        repository.register(first).await.unwrap();

        let endpoints = repository.list_for_owner(&scope).await.unwrap();

        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].owner_snapshot, BTreeSet::from([caller]));
    }

    #[tokio::test]
    async fn key_version_lookup_returns_only_endpoints_in_its_tenant_and_app_scope() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let request = request(BTreeSet::from([caller]));
        let scope = DeviceTokenEndpointKeyVersionScope {
            tenant_id: request.key.tenant_id,
            app_id: request.key.app_id,
            key_version: request.token_key_version,
        };
        let expected_key = request.key.clone();
        repository.register(request).await.unwrap();

        let endpoints = repository.list_for_key_version(&scope).await.unwrap();

        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].key, expected_key);
    }

    #[tokio::test]
    async fn empty_key_version_proof_is_rejected_until_references_are_removed() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let initial = request(BTreeSet::from([caller]));
        let scope = DeviceTokenEndpointKeyVersionScope {
            tenant_id: initial.key.tenant_id,
            app_id: initial.key.app_id,
            key_version: initial.token_key_version,
        };
        let key = initial.key.clone();
        repository.register(initial).await.unwrap();

        assert!(matches!(
            repository
                .record_empty_key_version_proof(&scope, Utc::now())
                .await,
            Err(RepositoryError::Validation(message))
                if message == "device-token key version still has endpoint references"
        ));

        repository
            .unregister(&key, caller, BTreeSet::from([caller]), Some(1))
            .await
            .unwrap();
        let audit = repository
            .record_empty_key_version_proof(&scope, Utc::now())
            .await
            .expect("empty reference proof");
        assert_eq!(audit.reference_count, 0);
        assert_eq!(audit.scope, scope);
        assert_eq!(repository.audits.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn stale_registration_cas_conflict_does_not_mutate_endpoint_or_outbox() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let first = request(BTreeSet::from([caller]));
        let key = first.key.clone();
        repository.register(first).await.unwrap();

        let mut stale = request(BTreeSet::from([caller]));
        stale.key = key.clone();
        stale.encrypted_token = vec![9, 9, 9];
        stale.expected_version = Some(0);
        assert!(matches!(
            repository.register(stale).await,
            Err(RepositoryError::Validation(message)) if message == "endpoint version conflict"
        ));
        assert_eq!(repository.find(&key).await.unwrap().unwrap().version, 1);
        assert_eq!(repository.list_outbox(&key).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn unregister_removes_only_caller_and_final_relation_removes_endpoint() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let other = DeviceTokenOwnerRelation {
            user_id: 8,
            device_id: 11,
        };
        let first = request(BTreeSet::from([caller, other]));
        let key = first.key.clone();
        repository.register(first).await.unwrap();

        assert!(repository
            .unregister(&key, caller, BTreeSet::from([caller, other]), Some(1))
            .await
            .unwrap());
        let endpoint = repository.find(&key).await.unwrap().unwrap();
        assert_eq!(endpoint.owner_snapshot, BTreeSet::from([other]));
        assert_eq!(endpoint.version, 2);

        assert!(repository
            .unregister(&key, other, BTreeSet::from([other]), Some(2))
            .await
            .unwrap());
        assert!(repository.find(&key).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn invalid_registration_has_no_endpoint_or_outbox_side_effect() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let mut invalid = request(BTreeSet::from([caller]));
        let key = invalid.key.clone();
        invalid.encrypted_token.clear();

        assert!(matches!(
            repository.register(invalid).await,
            Err(RepositoryError::Validation(message)) if message == "encrypted_token must not be empty"
        ));
        assert!(repository.find(&key).await.unwrap().is_none());
        assert!(repository.list_outbox(&key).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn unregister_is_idempotent_when_caller_relation_is_already_absent() {
        let repository = InMemoryEndpointRepository::default();
        let caller = DeviceTokenOwnerRelation {
            user_id: 7,
            device_id: 11,
        };
        let other = DeviceTokenOwnerRelation {
            user_id: 8,
            device_id: 11,
        };
        let first = request(BTreeSet::from([caller, other]));
        let key = first.key.clone();
        repository.register(first).await.unwrap();
        repository
            .unregister(&key, caller, BTreeSet::from([caller, other]), Some(1))
            .await
            .unwrap();

        assert!(!repository
            .unregister(&key, caller, BTreeSet::from([caller, other]), Some(2))
            .await
            .unwrap());
        assert_eq!(repository.list_outbox(&key).await.unwrap().len(), 2);
    }
}
