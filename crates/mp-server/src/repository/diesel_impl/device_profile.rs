//! Platform repository binding for the shared PostgreSQL device-profile store.

use async_trait::async_trait;
use mp_im::protocol::device_profile_postgres::{
    DeviceProfileStoreError, PostgresDeviceProfileStore,
};

use crate::db::DbPool;
use crate::repository::{
    DeviceProfileEntity, DeviceProfileRepository, DeviceProfileScope, NewDeviceProfileEntity,
    RepositoryError,
};

/// Exposes shared PostgreSQL profile storage through the platform repository contract.
pub struct DieselDeviceProfileRepository(PostgresDeviceProfileStore);

impl DieselDeviceProfileRepository {
    /// Use the platform's PostgreSQL connection pool.
    pub fn new(pool: DbPool) -> Self {
        Self(PostgresDeviceProfileStore::new(pool))
    }
}

#[async_trait]
impl DeviceProfileRepository for DieselDeviceProfileRepository {
    /// Returns the version written in the scoped upsert.
    async fn upsert(
        &self,
        profile: NewDeviceProfileEntity,
    ) -> Result<DeviceProfileEntity, RepositoryError> {
        self.0.upsert(profile).await.map_err(repository_error)
    }

    /// Looks up only the fully specified profile.
    async fn find_exact(
        &self,
        scope: &DeviceProfileScope,
    ) -> Result<Option<DeviceProfileEntity>, RepositoryError> {
        self.0.find_exact(scope).await.map_err(repository_error)
    }
}

/// Preserves the platform error categories for callers of the native repository.
fn repository_error(error: DeviceProfileStoreError) -> RepositoryError {
    match error {
        DeviceProfileStoreError::Validation(reason) => RepositoryError::Validation(reason),
        DeviceProfileStoreError::Serialization(error) => error.into(),
        DeviceProfileStoreError::Connection(error) => error.into(),
        DeviceProfileStoreError::Database(error) => error.into(),
        DeviceProfileStoreError::Task(error) => RepositoryError::Internal(error.to_string()),
    }
}
