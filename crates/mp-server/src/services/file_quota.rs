//! Per-miniapp object storage accounting within the caller's file transaction.

use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    errors::{ErrorCode, JsonApiError},
    schema::mp_file::file_quota_usage as quota,
};

/// Atomically accounts for bytes and files in one tenant and miniapp.
pub struct FileQuota;

impl FileQuota {
    /// Reserves one file's verified size on the same tenant transaction as publication.
    pub fn reserve(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        miniapp_id: Uuid,
        size_bytes: u64,
        limit_bytes: u64,
    ) -> Result<(), JsonApiError> {
        let max_used_before_reservation = limit_bytes
            .min(i64::MAX as u64)
            .checked_sub(size_bytes)
            .ok_or_else(|| JsonApiError::new(ErrorCode::FileQuotaExceeded))?;
        let size = size_bytes as i64;
        diesel::insert_into(quota::table)
            .values((
                quota::tenant_id.eq(tenant_id),
                quota::miniapp_id.eq(miniapp_id),
            ))
            .on_conflict((quota::tenant_id, quota::miniapp_id))
            .do_nothing()
            .execute(conn)
            .map_err(quota_database_error)?;
        let changed = diesel::update(
            quota::table
                .find((tenant_id, miniapp_id))
                .filter(quota::used_bytes.between(0, max_used_before_reservation as i64))
                .filter(quota::file_count.between(0, i64::MAX - 1)),
        )
        .set((
            quota::used_bytes.eq(quota::used_bytes + size),
            quota::file_count.eq(quota::file_count + 1),
        ))
        .execute(conn)
        .map_err(quota_database_error)?;
        tracing::debug!(target: "storage.file_quota", %tenant_id, %miniapp_id, size_bytes, limit_bytes, changed, "file quota reservation");
        if changed == 0 {
            return Err(JsonApiError::new(ErrorCode::FileQuotaExceeded));
        }
        Ok(())
    }

    /// Releases one file's stored size on the same tenant transaction as deletion.
    pub fn release(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        miniapp_id: Uuid,
        size_bytes: u64,
    ) -> Result<(), JsonApiError> {
        let size = i64::try_from(size_bytes)
            .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let changed = diesel::update(
            quota::table
                .find((tenant_id, miniapp_id))
                .filter(quota::used_bytes.ge(size))
                .filter(quota::file_count.gt(0)),
        )
        .set((
            quota::used_bytes.eq(quota::used_bytes - size),
            quota::file_count.eq(quota::file_count - 1),
        ))
        .execute(conn)
        .map_err(quota_database_error)?;
        tracing::debug!(target: "storage.file_quota", %tenant_id, %miniapp_id, size_bytes, changed, "file quota release");
        if changed == 0 {
            return Err(JsonApiError::new(ErrorCode::ServiceUnavailable));
        }
        Ok(())
    }
}

/// Keeps database errors out of the API envelope.
fn quota_database_error(error: diesel::result::Error) -> JsonApiError {
    tracing::debug!(target: "storage.file_quota", error_kind = ?std::mem::discriminant(&error), "file quota database error");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
