//! Persistence contracts for host identities, credentials and administrators.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, BigInt, Binary, Bool, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName,
};
use mp_observability::types::Secret;
use serde_json::Value;
use uuid::Uuid;

use super::RepositoryError;

/// Profile supplied by the identity service when it creates a host app.
pub struct NewHostApp {
    pub host_ref: String,
    pub name: String,
    pub platforms: Vec<String>,
    pub bundle_ids: Value,
    pub user_source: String,
}

/// Persisted host profile, including the revision used by tenant APIs.
#[derive(QueryableByName)]
pub struct HostApp {
    #[diesel(sql_type = SqlUuid)]
    pub id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    pub host_ref: String,
    #[diesel(sql_type = Text)]
    pub name: String,
    #[diesel(sql_type = Array<Text>)]
    pub platforms: Vec<String>,
    #[diesel(sql_type = Jsonb)]
    pub bundle_ids: Value,
    #[diesel(sql_type = Text)]
    pub user_source: String,
    #[diesel(sql_type = Text)]
    pub state: String,
    #[diesel(sql_type = BigInt)]
    pub revision: i64,
}

/// Credential material already derived and wrapped by the service layer.
pub struct NewHostKey {
    pub host_key: String,
    pub secret_hash: Secret<String>,
    pub sign_key_enc: Secret<Vec<u8>>,
    pub environment: String,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Key metadata visible to host administration without the stored credential materials.
#[derive(QueryableByName)]
pub struct HostKey {
    #[diesel(sql_type = SqlUuid)]
    pub id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = Text)]
    pub host_key: String,
    #[diesel(sql_type = Text)]
    pub environment: String,
    #[diesel(sql_type = Text)]
    pub state: String,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub expires_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Trusted signing inputs returned by the singleton distribution lookup.
#[derive(QueryableByName)]
pub struct HostSigningKey {
    #[diesel(embed)]
    pub key: HostKey,
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    pub tenant_domain: String,
    #[diesel(sql_type = Text)]
    pub tenant_state: String,
    #[diesel(sql_type = Text)]
    pub host_state: String,
    #[diesel(sql_type = Binary, deserialize_as = Vec<u8>)]
    pub sign_key_enc: Secret<Vec<u8>>,
}

/// Redis lookup hint with no secret, envelope or tenant-domain text.
#[cfg(feature = "redis-cache")]
#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct HostSigningMetadata {
    pub key_id: Uuid,
    pub tenant_id: Uuid,
    pub host_app_id: Uuid,
    pub state: String,
    pub environment: String,
}

#[cfg(feature = "redis-cache")]
impl From<&HostSigningKey> for HostSigningMetadata {
    /// Project only the metadata assigned to the Redis lookup cache.
    fn from(live: &HostSigningKey) -> Self {
        Self {
            key_id: live.key.id,
            tenant_id: live.tenant_id,
            host_app_id: live.key.host_app_id,
            state: live.key.state.clone(),
            environment: live.key.environment.clone(),
        }
    }
}

/// Current host and tenant state plus active-key occupancy for one environment.
#[derive(QueryableByName)]
pub struct HostKeySlot {
    #[diesel(sql_type = Text)]
    pub tenant_state: String,
    #[diesel(sql_type = Text)]
    pub host_state: String,
    #[diesel(sql_type = Bool)]
    pub has_active_key: bool,
}

/// Tenant-scoped key metadata and the live states needed for key management.
#[derive(QueryableByName)]
pub struct HostKeyTarget {
    #[diesel(embed)]
    pub key: HostKey,
    #[diesel(sql_type = Text)]
    pub tenant_state: String,
    #[diesel(sql_type = Text)]
    pub host_state: String,
}

/// Host identity stores on caller-owned database connections.
pub trait HostAppRepository: Send + Sync {
    /// Persist a new host app under its authenticated tenant.
    fn create_host(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        data: &NewHostApp,
    ) -> Result<HostApp, RepositoryError>;

    /// Persist a host whose UUIDv7 already supplied its public reference.
    fn create_host_with_id(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        id: Uuid,
        data: &NewHostApp,
    ) -> Result<HostApp, RepositoryError>;

    /// Look up a host by its external reference under the authenticated tenant.
    fn find_host(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_ref: &str,
    ) -> Result<Option<HostApp>, RepositoryError>;

    /// Changes the scoped host state and queues R8 on suspension.
    fn set_suspended(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        suspended: bool,
    ) -> Result<bool, RepositoryError>;

    /// Insert prepared key material for a host owned by the tenant.
    fn insert_key(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        data: &NewHostKey,
    ) -> Result<HostKey, RepositoryError>;

    /// Hold the scoped host row lock in the caller's transaction before changing its key slots.
    fn lock_host(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
    ) -> Result<(), RepositoryError>;

    /// Read whether this tenant-owned host already has an active key in the environment.
    fn key_slot(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        environment: &str,
    ) -> Result<Option<HostKeySlot>, RepositoryError>;

    /// Resolve a key and its host under the caller's authenticated tenant.
    fn key_target(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<Option<HostKeyTarget>, RepositoryError>;

    /// Revoke prior rotating keys in a row-locked host's environment.
    fn retire_rotating_keys(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        environment: &str,
    ) -> Result<Vec<HostKey>, RepositoryError>;

    /// Move the locked host's active key into its grace period with the supplied deadline.
    fn start_key_rotation(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        key_id: Uuid,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, RepositoryError>;

    /// Revoke a key while the caller holds its host lock, returning whether it changed.
    fn revoke_key(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<bool, RepositoryError>;

    /// List metadata for a host's keys, including revoked keys.
    fn list_keys(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
    ) -> Result<Vec<HostKey>, RepositoryError>;

    /// Grant a role assignment when both the user and the host belong to the tenant.
    fn grant_admin(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        user_id: i64,
    ) -> Result<bool, RepositoryError>;

    /// Return assigned administrators that still belong to the host's tenant.
    fn admin_ids(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
    ) -> Result<Vec<i64>, RepositoryError>;

    /// Remove an existing administrator assignment from a tenant-owned host.
    fn revoke_admin(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        user_id: i64,
    ) -> Result<bool, RepositoryError>;

    /// Resolve one eligible signing key with the distribution role before the tenant is trusted.
    fn find_signing_key(
        &self,
        conn: &mut PgConnection,
        host_key: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<HostSigningKey>, RepositoryError>;
}
