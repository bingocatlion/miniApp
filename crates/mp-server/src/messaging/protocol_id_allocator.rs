//! Compatibility adapter from the platform database manager to the shared IM allocator.

use crate::repository::{DatabaseBackend, DatabaseManager, RepositoryError};
use mp_im::protocol::id_allocator::{
    ProtocolIdAllocationError, ProtocolIdAllocator as SharedAllocator,
};
pub use mp_im::protocol::id_allocator::{
    CHANNEL_MAX_ID, CHANNEL_MIN_ID, CHAT_MAX_ID, CHAT_MIN_ID, SECRET_CHAT_MAX_ID,
    SECRET_CHAT_MIN_ID, USER_MAX_ID, USER_MIN_ID,
};

/// Adapts the platform's selected database for existing registration callers.
#[derive(Clone)]
pub struct ProtocolIdAllocator(SharedAllocator);

impl From<ProtocolIdAllocationError> for RepositoryError {
    /// Retains the repository error classifications used by platform callers.
    fn from(error: ProtocolIdAllocationError) -> Self {
        match error {
            #[cfg(feature = "diesel-backend")]
            ProtocolIdAllocationError::Postgres(error) => error.into(),
            #[cfg(not(feature = "diesel-backend"))]
            ProtocolIdAllocationError::Postgres(error) => Self::Query(error.to_string()),
            #[cfg(feature = "diesel-backend")]
            ProtocolIdAllocationError::Pool(error) => error.into(),
            #[cfg(not(feature = "diesel-backend"))]
            ProtocolIdAllocationError::Pool(error) => Self::Connection(error.to_string()),
            ProtocolIdAllocationError::Query(reason) => Self::Query(reason),
            ProtocolIdAllocationError::Validation(reason) => Self::Validation(reason),
            ProtocolIdAllocationError::Internal(reason) => Self::Internal(reason),
        }
    }
}

impl ProtocolIdAllocator {
    /// Reserves or reads the verified platform subject's global ID inside the caller's tenant transaction.
    #[cfg(feature = "diesel-backend")]
    pub fn allocate_platform_user_id_in_tx(
        conn: &mut crate::db::DbConnection,
        tenant_id: uuid::Uuid,
        subject_id: uuid::Uuid,
    ) -> Result<Option<i64>, RepositoryError> {
        use diesel::sql_types::{BigInt, Nullable, Uuid as SqlUuid};
        use diesel::RunQueryDsl;

        #[derive(diesel::QueryableByName)]
        struct UserId {
            #[diesel(sql_type = Nullable<BigInt>)]
            im_user_id: Option<i64>,
        }

        let row = diesel::sql_query("SELECT mp_im.allocate_protocol_user($1, $2) AS im_user_id")
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(subject_id)
            .get_result::<UserId>(conn)?;
        tracing::debug!(%tenant_id, allocated = row.im_user_id.is_some(), "resolved platform IM user ID");
        Ok(row.im_user_id)
    }

    /// Selects the configured platform connection for compatibility callers.
    pub fn from_database_manager(db_manager: &DatabaseManager) -> Result<Self, RepositoryError> {
        match db_manager.backend() {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel | DatabaseBackend::MySql | DatabaseBackend::Sqlite => {
                let pool = db_manager.diesel_pool().ok_or_else(|| {
                    RepositoryError::Configuration(
                        "diesel pool is missing for protocol id allocator".to_string(),
                    )
                })?;
                Ok(Self(SharedAllocator::from_postgres(pool.clone())))
            }
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                let session = db_manager.scylla_session().ok_or_else(|| {
                    RepositoryError::Configuration(
                        "ScyllaDB session is missing for protocol id allocator".to_string(),
                    )
                })?;
                Ok(Self(SharedAllocator::from_scylla(session)))
            }
            _ => Err(RepositoryError::Configuration(
                "protocol id allocator backend is not compiled".to_string(),
            )),
        }
    }

    /// Seeds missing ranges through the selected adapter.
    pub async fn ensure_schema(&self, app_id: i64) -> Result<(), RepositoryError> {
        self.0.ensure_schema(app_id).await.map_err(Into::into)
    }

    /// Allocates the next user ID through the selected adapter.
    pub async fn allocate_user_id(&self, app_id: i64) -> Result<i64, RepositoryError> {
        self.0.allocate_user_id(app_id).await.map_err(Into::into)
    }
}
