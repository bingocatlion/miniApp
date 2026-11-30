//! PostgreSQL storage shared by the compatibility and independent IM hosts.

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{BigInt, Text, Timestamptz, Uuid as SqlUuid};
use mp_kernel::im_device_profile::{
    DeviceProfileEntity, DeviceProfileScope, NewDeviceProfileEntity,
};
use uuid::Uuid;

use crate::tenancy::run_for_tenant;

type PgPool = Pool<ConnectionManager<PgConnection>>;

/// Storage failures from a scoped device profile operation.
#[derive(Debug, thiserror::Error)]
pub enum DeviceProfileStoreError {
    #[error("invalid device profile: {0}")]
    Validation(String),
    #[error("profile metadata serialization failed: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error(transparent)]
    Connection(#[from] diesel::r2d2::PoolError),
    #[error(transparent)]
    Database(#[from] diesel::result::Error),
    #[error(transparent)]
    Task(#[from] tokio::task::JoinError),
}

/// Stores and reads metadata using the complete authenticated scope.
pub struct PostgresDeviceProfileStore(PgPool);

impl PostgresDeviceProfileStore {
    /// Uses the gateway's existing PostgreSQL pool and RLS role.
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    /// Upserts the profile and returns the version written by this transaction.
    pub async fn upsert(
        &self,
        profile: NewDeviceProfileEntity,
    ) -> Result<DeviceProfileEntity, DeviceProfileStoreError> {
        profile
            .validate()
            .map_err(DeviceProfileStoreError::Validation)?;
        let capabilities = serde_json::to_string(&profile.capabilities)?;
        let pool = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let scope = profile.scope;
            let mut conn = pool.get()?;
            let record = run_for_tenant(&mut conn, scope.tenant_id, |conn| {
                let row = diesel::sql_query(UPSERT_PROFILE)
                    .bind::<SqlUuid, _>(scope.tenant_id)
                    .bind::<BigInt, _>(scope.app_id)
                    .bind::<BigInt, _>(scope.user_id)
                    .bind::<BigInt, _>(scope.device_id)
                    .bind::<Text, _>(profile.platform)
                    .bind::<Text, _>(profile.device_model)
                    .bind::<Text, _>(profile.system_version)
                    .bind::<Text, _>(profile.app_version)
                    .bind::<Text, _>(profile.locale)
                    .bind::<Text, _>(capabilities)
                    .get_result::<ProfileRow>(conn)?;
                row.into_entity()
            })?;
            tracing::debug!(
                app_id = scope.app_id,
                version = record.version,
                "scoped device profile written"
            );
            Ok(record)
        })
        .await?
    }

    /// Looks up this exact profile within its tenant transaction.
    pub async fn find_exact(
        &self,
        scope: &DeviceProfileScope,
    ) -> Result<Option<DeviceProfileEntity>, DeviceProfileStoreError> {
        scope
            .validate()
            .map_err(DeviceProfileStoreError::Validation)?;
        let scope = scope.clone();
        let pool = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let record = run_for_tenant(&mut conn, scope.tenant_id, |conn| {
                diesel::sql_query(SELECT_PROFILE)
                    .bind::<SqlUuid, _>(scope.tenant_id)
                    .bind::<BigInt, _>(scope.app_id)
                    .bind::<BigInt, _>(scope.user_id)
                    .bind::<BigInt, _>(scope.device_id)
                    .get_result::<ProfileRow>(conn)
                    .optional()?
                    .map(ProfileRow::into_entity)
                    .transpose()
            })?;
            tracing::debug!(
                app_id = scope.app_id,
                found = record.is_some(),
                "scoped device profile lookup"
            );
            Ok(record)
        })
        .await?
    }
}

const UPSERT_PROFILE: &str = "INSERT INTO ab_im.device_profile_records AS existing
    (tenant_id, app_id, user_id, device_id, platform, device_model, system_version,
     app_version, locale, capabilities)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
    ON CONFLICT (tenant_id, app_id, user_id, device_id) DO UPDATE
    SET platform = EXCLUDED.platform, device_model = EXCLUDED.device_model,
        system_version = EXCLUDED.system_version, app_version = EXCLUDED.app_version,
        locale = EXCLUDED.locale, capabilities = EXCLUDED.capabilities,
        last_seen_at = CURRENT_TIMESTAMP, version = existing.version + 1
    RETURNING tenant_id, app_id, user_id, device_id, platform, device_model, system_version,
              app_version, locale, capabilities, created_at, last_seen_at, version";

const SELECT_PROFILE: &str = "SELECT tenant_id, app_id, user_id, device_id, platform,
    device_model, system_version, app_version, locale, capabilities, created_at, last_seen_at, version
    FROM ab_im.device_profile_records
    WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4";

#[derive(QueryableByName)]
struct ProfileRow {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = Text)]
    platform: String,
    #[diesel(sql_type = Text)]
    device_model: String,
    #[diesel(sql_type = Text)]
    system_version: String,
    #[diesel(sql_type = Text)]
    app_version: String,
    #[diesel(sql_type = Text)]
    locale: String,
    #[diesel(sql_type = Text)]
    capabilities: String,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    last_seen_at: DateTime<Utc>,
    #[diesel(sql_type = BigInt)]
    version: i64,
}

impl ProfileRow {
    /// Decodes the stored receipt and bounded profile fields.
    fn into_entity(self) -> Result<DeviceProfileEntity, DeviceProfileStoreError> {
        Ok(DeviceProfileEntity {
            scope: DeviceProfileScope {
                tenant_id: self.tenant_id,
                app_id: self.app_id,
                user_id: self.user_id,
                device_id: self.device_id,
            },
            platform: self.platform,
            device_model: self.device_model,
            system_version: self.system_version,
            app_version: self.app_version,
            locale: self.locale,
            capabilities: serde_json::from_str(&self.capabilities)?,
            created_at: self.created_at,
            last_seen_at: self.last_seen_at,
            version: self.version,
        })
    }
}
