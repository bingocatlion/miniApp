//! Persisted device-token endpoint, owner and outbox types shared by IM hosts.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

pub use super::endpoint::DeviceTokenEndpointKey;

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
    pub fn pending(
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
    /// Returns the stable status name persisted by endpoint storage backends.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Leased => "leased",
            Self::Delivered => "delivered",
        }
    }

    /// Decodes the persisted status and reports unknown values as invalid stored data.
    pub fn parse(value: &str) -> Result<Self, EndpointStoreError> {
        match value {
            "pending" => Ok(Self::Pending),
            "leased" => Ok(Self::Leased),
            "delivered" => Ok(Self::Delivered),
            _ => Err(EndpointStoreError::Serialization(format!(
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

/// Persistence failures in the IM device-token aggregate.
#[derive(Debug, thiserror::Error)]
pub enum EndpointStoreError {
    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Already exists: {0}")]
    AlreadyExists(String),

    #[error("Connection error: {0}")]
    Connection(String),

    #[error("Query error: {0}")]
    Query(String),

    #[error("Configuration error: {0}")]
    Configuration(String),

    #[error("Serialization error: {0}")]
    Serialization(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Internal error: {0}")]
    Internal(String),
}
