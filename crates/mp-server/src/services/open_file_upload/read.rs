//! Scoped lookup and delivery of completed application files.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{BigInt, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::RepositoryError,
};

use super::{
    access_error, active_issuer, load_file_access, unavailable, FileAccessScope, ObjectKey,
    OpenFileUploadService, TenantTx,
};

const DOWNLOAD_TTL_SECS: u64 = 600;

#[derive(QueryableByName)]
struct OpenFileRecord {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    app_id: Uuid,
    #[diesel(sql_type = Text)]
    filename: String,
    #[diesel(sql_type = BigInt)]
    size: i64,
    #[diesel(sql_type = Text)]
    content_type: String,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Text)]
    bucket: String,
    #[diesel(sql_type = Text)]
    storage_path: String,
}

impl OpenFileUploadService {
    /// Returns metadata for an active app-owned file without internal storage fields.
    pub(crate) async fn metadata(
        &self,
        host: &str,
        digest: [u8; 32],
        reference: &str,
    ) -> Result<Value, JsonApiError> {
        let file = self.readable_file(host, digest, reference).await?;
        Ok(json!({
            "file_ref": reference,
            "filename": file.filename,
            "size": file.size,
            "content_type": file.content_type,
            "created_at": file.created_at,
        }))
    }

    /// Issues a short-lived GET capability for the inspected tenant and application object.
    pub(crate) async fn download_url(
        &self,
        host: &str,
        digest: [u8; 32],
        reference: &str,
    ) -> Result<String, JsonApiError> {
        let file = self.readable_file(host, digest, reference).await?;
        let owner = file
            .storage_path
            .split('/')
            .nth(3)
            .ok_or_else(unavailable)?;
        let key = ObjectKey::user_file(file.tenant_id, file.app_id, owner, reference)
            .map_err(|_| unavailable())?;
        if key.as_str() != file.storage_path {
            return Err(unavailable());
        }
        let signed = self
            .storage
            .generate_presigned_download_url(&file.bucket, key.as_str(), DOWNLOAD_TTL_SECS)
            .await
            .map_err(|_| unavailable())?;
        tracing::debug!("authorized Open file download");
        Ok(signed.url)
    }

    /// Resolves the issuer and file under the current tenant, app and OAuth owner.
    async fn readable_file(
        &self,
        host: &str,
        digest: [u8; 32],
        reference: &str,
    ) -> Result<OpenFileRecord, JsonApiError> {
        let id = PublicIdKind::File
            .decode(reference)
            .map(Uuid::from_u128)
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
        let host = host.to_owned();
        let pool = self.pool.clone();
        let clock = self.clock.clone();
        let base_domain = self.base_domain.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            let Some(tenant) = active_issuer(&mut conn, &host, base_domain.as_deref())? else {
                return Ok(Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)));
            };
            TenantTx::run(&mut conn, tenant, |conn| {
                let grant = match load_file_access(
                    conn,
                    tenant,
                    &digest,
                    clock.now(),
                    FileAccessScope::Read,
                )? {
                    Ok(grant) => grant,
                    Err(denial) => return Ok(Err(access_error(denial))),
                };
                let file = diesel::sql_query(
                    "SELECT tenant_id, app_id, original_name AS filename, file_size AS size,
                            coalesce(mime_type,'application/octet-stream') AS content_type,
                            created_at, bucket, storage_path
                      FROM public.files
                      WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND scope='miniapp_user'
                        AND ($4 IS NULL OR owner_user_id=$4)
                        AND upload_status='completed' AND deleted_at IS NULL",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<SqlUuid, _>(grant.app)
                .bind::<SqlUuid, _>(id)
                .bind::<Nullable<SqlUuid>, _>(grant.user)
                .get_result(conn)
                .optional()?;
                Ok(file.ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound)))
            })
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|error: RepositoryError| {
            tracing::warn!(kind = ?std::mem::discriminant(&error), "Open file read unavailable");
            unavailable()
        })?
    }
}
