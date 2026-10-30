//! Native ScyllaDB persistence for bounded device profile metadata.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::value::{CqlValue, Row};
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    DeviceProfileEntity, DeviceProfileRepository, DeviceProfileScope, NewDeviceProfileEntity,
    RepositoryError,
};

type ProfileRow = (
    Uuid,
    i64,
    i64,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    DateTime<Utc>,
    DateTime<Utc>,
    i64,
);

/// ScyllaDB-backed profile repository with a complete scope partition key.
pub struct ScyllaDeviceProfileRepository {
    session: Arc<Session>,
}

impl ScyllaDeviceProfileRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn load_exact(
        &self,
        scope: &DeviceProfileScope,
    ) -> Result<Option<DeviceProfileEntity>, RepositoryError> {
        self.session
            .query_unpaged(
                "SELECT tenant_id, app_id, user_id, device_id, platform, device_model, system_version, app_version, locale, capabilities, created_at, last_seen_at, version FROM device_profile_records WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ?",
                (scope.tenant_id, scope.app_id, scope.user_id, scope.device_id),
            )
            .await?
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<ProfileRow>()
            .map_err(query)?
            .map(row_to_entity)
            .transpose()
    }
}

#[async_trait]
impl DeviceProfileRepository for ScyllaDeviceProfileRepository {
    async fn upsert(
        &self,
        profile: NewDeviceProfileEntity,
    ) -> Result<DeviceProfileEntity, RepositoryError> {
        profile.validate().map_err(RepositoryError::Validation)?;
        let scope = profile.scope.clone();
        let capabilities = serde_json::to_string(&profile.capabilities)?;
        let now = Utc::now();
        if applied(
            self.session
                .query_unpaged(
                    "INSERT INTO device_profile_records (tenant_id, app_id, user_id, device_id, platform, device_model, system_version, app_version, locale, capabilities, created_at, last_seen_at, version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1) IF NOT EXISTS",
                    (scope.tenant_id, scope.app_id, scope.user_id, scope.device_id, profile.platform.as_str(), profile.device_model.as_str(), profile.system_version.as_str(), profile.app_version.as_str(), profile.locale.as_str(), capabilities.as_str(), now, now),
                )
                .await?,
        )? {
            return self.load_exact(&scope).await?.ok_or_else(|| RepositoryError::NotFound("device profile was not found after insert".into()));
        }

        // Every conditional retry observes and advances the persisted version.
        for _ in 0..8 {
            let current = self.load_exact(&scope).await?.ok_or_else(|| {
                RepositoryError::NotFound("device profile disappeared during update".into())
            })?;
            if applied(
                self.session
                    .query_unpaged(
                        "UPDATE device_profile_records SET platform = ?, device_model = ?, system_version = ?, app_version = ?, locale = ?, capabilities = ?, last_seen_at = ?, version = ? WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? IF version = ?",
                        (profile.platform.as_str(), profile.device_model.as_str(), profile.system_version.as_str(), profile.app_version.as_str(), profile.locale.as_str(), capabilities.as_str(), now, current.version + 1, scope.tenant_id, scope.app_id, scope.user_id, scope.device_id, current.version),
                    )
                    .await?,
            )? {
                return self.load_exact(&scope).await?.ok_or_else(|| RepositoryError::NotFound("device profile was not found after update".into()));
            }
        }
        Err(RepositoryError::Query(
            "device profile update exceeded Scylla conditional retry budget".into(),
        ))
    }

    async fn find_exact(
        &self,
        scope: &DeviceProfileScope,
    ) -> Result<Option<DeviceProfileEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.load_exact(scope).await
    }
}

fn row_to_entity(row: ProfileRow) -> Result<DeviceProfileEntity, RepositoryError> {
    let (
        tenant_id,
        app_id,
        user_id,
        device_id,
        platform,
        device_model,
        system_version,
        app_version,
        locale,
        capabilities,
        created_at,
        last_seen_at,
        version,
    ) = row;
    let scope = DeviceProfileScope {
        tenant_id,
        app_id,
        user_id,
        device_id,
    };
    scope.validate().map_err(RepositoryError::Serialization)?;
    Ok(DeviceProfileEntity {
        scope,
        platform,
        device_model,
        system_version,
        app_version,
        locale,
        capabilities: serde_json::from_str(&capabilities)?,
        created_at,
        last_seen_at,
        version,
    })
}

fn applied(result: scylla::response::query_result::QueryResult) -> Result<bool, RepositoryError> {
    let row = result
        .into_rows_result()
        .map_err(query)?
        .maybe_first_row::<Row>()
        .map_err(query)?
        .ok_or_else(|| RepositoryError::Query("Scylla LWT returned no row".into()))?;
    match row.columns.first() {
        Some(Some(CqlValue::Boolean(value))) => Ok(*value),
        _ => Err(RepositoryError::Query(
            "Scylla LWT result lacked [applied]".into(),
        )),
    }
}

fn query(error: impl std::fmt::Display) -> RepositoryError {
    RepositoryError::Query(error.to_string())
}
