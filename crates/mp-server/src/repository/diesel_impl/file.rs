//! Diesel File Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;
use uuid::Uuid;

use super::tenant_tx::{SystemScope, TenantTx};
use crate::db::DbPool;
use crate::models::file::{
    AttachmentEncryptType as ModelEncryptType, FileContentType as ModelContentType,
    FileEntity as DieselFileEntity, NewFileEntity as DieselNewFileEntity,
    StorageMode as ModelStorageMode, UpdateFileEntity as DieselUpdateFileEntity,
    UploadStatus as ModelUploadStatus,
};
use crate::repository::{
    file_repository_slow_query_threshold, log_file_repository_slow_operation,
    AttachmentEncryptType, FileContentType, FileEntity, FileFilter, FileRepository, NewFileEntity,
    PagedResult, Pagination, RepositoryError, StorageMode, UpdateFileEntity, UploadStatus,
};
use crate::schema::files;

// Open files use an OAuth subject and have their own authorization path.
const OPEN_FILE_SCOPE: &str = "miniapp_user";

/// Tenant owning file `id` (system read; files are resolved by globally unique ids).
fn file_tenant(conn: &mut diesel::PgConnection, id: Uuid) -> Result<Option<Uuid>, RepositoryError> {
    TenantTx::run_system(conn, SystemScope::OpsReadonly, |c| {
        Ok(files::table
            .find(id)
            .filter(files::scope.ne(OPEN_FILE_SCOPE))
            .select(files::tenant_id)
            .first::<Uuid>(c)
            .optional()?)
    })
}

/// Diesel 文件 Repository
pub struct DieselFileRepository {
    pool: DbPool,
}

impl DieselFileRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// 转换 repository 枚举到 model 枚举
    fn convert_encrypt_type(t: AttachmentEncryptType) -> ModelEncryptType {
        match t {
            AttachmentEncryptType::None => ModelEncryptType::None,
            AttachmentEncryptType::AesCbc => ModelEncryptType::AesCbc,
            AttachmentEncryptType::AesGcm => ModelEncryptType::AesGcm,
            AttachmentEncryptType::ChaCha20 => ModelEncryptType::ChaCha20,
        }
    }

    fn convert_content_type(t: FileContentType) -> ModelContentType {
        match t {
            FileContentType::Unknown => ModelContentType::Unknown,
            FileContentType::Image => ModelContentType::Image,
            FileContentType::Video => ModelContentType::Video,
            FileContentType::Audio => ModelContentType::Audio,
            FileContentType::Document => ModelContentType::Document,
            FileContentType::Archive => ModelContentType::Archive,
            FileContentType::Text => ModelContentType::Text,
            FileContentType::Gif => ModelContentType::Gif,
            FileContentType::Other => ModelContentType::Other,
        }
    }

    fn convert_storage_mode(m: StorageMode) -> ModelStorageMode {
        match m {
            StorageMode::Local => ModelStorageMode::Local,
            StorageMode::ProxyS3 => ModelStorageMode::ProxyS3,
            StorageMode::DirectS3 => ModelStorageMode::DirectS3,
        }
    }

    fn convert_upload_status(s: UploadStatus) -> ModelUploadStatus {
        match s {
            UploadStatus::Pending => ModelUploadStatus::Pending,
            UploadStatus::Uploading => ModelUploadStatus::Uploading,
            UploadStatus::Completed => ModelUploadStatus::Completed,
            UploadStatus::Failed => ModelUploadStatus::Failed,
        }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_file_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            file_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl FileRepository for DieselFileRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                // File ids are globally unique and resolved before the tenant is known: system read.
                let file = TenantTx::run_system(&mut conn, SystemScope::OpsReadonly, |c| {
                    Ok(files::table
                        .find(db_id)
                        .filter(files::scope.ne(OPEN_FILE_SCOPE))
                        .filter(files::deleted_at.is_null())
                        .select(DieselFileEntity::as_select())
                        .first(c)
                        .optional()?)
                })?;

                Ok(file.map(FileEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_file_id(&self, file_id: &str) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.diesel.find_by_file_id", async move {
            let pool = self.pool.clone();
            let file_id = file_id.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let file = TenantTx::run_system(&mut conn, SystemScope::OpsReadonly, |c| {
                    Ok(files::table
                        .filter(files::file_id.eq(&file_id))
                        .filter(files::scope.ne(OPEN_FILE_SCOPE))
                        .filter(files::deleted_at.is_null())
                        .select(DieselFileEntity::as_select())
                        .first(c)
                        .optional()?)
                })?;

                Ok(file.map(FileEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_md5(
        &self,
        tenant_id: Uuid,
        bucket: &str,
        md5: &str,
    ) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.diesel.find_by_md5", async move {
            let pool = self.pool.clone();
            let bucket = bucket.to_string();
            let md5 = md5.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let file = TenantTx::run(&mut conn, tenant_id, |c| {
                    Ok(files::table
                        .filter(files::tenant_id.eq(tenant_id))
                        .filter(files::bucket.eq(&bucket))
                        .filter(files::scope.ne(OPEN_FILE_SCOPE))
                        .filter(files::md5_hash.eq(&md5))
                        .filter(files::upload_status.eq(ModelUploadStatus::Completed))
                        .filter(files::deleted_at.is_null())
                        .select(DieselFileEntity::as_select())
                        .first(c)
                        .optional()?)
                })?;

                Ok(file.map(FileEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError> {
        self.observe_slow_query("file_repository.diesel.create", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let created_id = file.id;

                let new_file = DieselNewFileEntity {
                    id: created_id,
                    tenant_id: file.tenant_id,
                    uploader_id: file.uploader_id,
                    file_id: file.file_id,
                    original_name: file.original_name,
                    file_size: file.file_size,
                    md5_hash: file.md5_hash,
                    mime_type: file.mime_type,
                    encrypt_type: Self::convert_encrypt_type(file.encrypt_type),
                    content_type: Self::convert_content_type(file.content_type),
                    storage_mode: Self::convert_storage_mode(file.storage_mode),
                    bucket: file.bucket,
                    storage_path: file.storage_path,
                    is_multipart: file.is_multipart,
                    multipart_upload_id: file.multipart_upload_id,
                    total_parts: file.total_parts,
                    uploaded_parts: file.uploaded_parts,
                    upload_status: Self::convert_upload_status(file.upload_status),
                    encryption_key: file.encryption_key,
                    media_role: file.media_role,
                    relation_flags: file.relation_flags,
                    variant_type: file.variant_type,
                    variant_param_hash: file.variant_param_hash,
                    source_uuid: file.source_uuid,
                    source_file_id: file.source_file_id,
                    cover_file_id: file.cover_file_id,
                    cover_params_json: file.cover_params_json,
                    media_metadata_json: file.media_metadata_json,
                    processing_status: file.processing_status,
                    processing_error_json: file.processing_error_json,
                };

                let tenant_id = new_file.tenant_id;
                let created: DieselFileEntity = TenantTx::run(&mut conn, tenant_id, |c| {
                    Ok(diesel::insert_into(files::table)
                        .values(new_file)
                        .returning(DieselFileEntity::as_returning())
                        .get_result(c)?)
                })?;

                Ok(FileEntity::from(created))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update(
        &self,
        id: Uuid,
        file: UpdateFileEntity,
    ) -> Result<FileEntity, RepositoryError> {
        self.observe_slow_query("file_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                let update = DieselUpdateFileEntity {
                    storage_path: file.storage_path,
                    uploaded_parts: file.uploaded_parts,
                    upload_status: file.upload_status.map(Self::convert_upload_status),
                    completed_at: file.completed_at,
                    deleted_at: file.deleted_at,
                    media_role: file.media_role,
                    relation_flags: file.relation_flags,
                    variant_type: file.variant_type,
                    variant_param_hash: file.variant_param_hash,
                    source_uuid: file.source_uuid,
                    source_file_id: file.source_file_id,
                    cover_file_id: file.cover_file_id,
                    cover_params_json: file.cover_params_json,
                    media_metadata_json: file.media_metadata_json,
                    processing_status: file.processing_status,
                    processing_error_json: file.processing_error_json,
                };

                let tenant_id =
                    file_tenant(&mut conn, db_id)?.ok_or(diesel::result::Error::NotFound)?;
                let updated: DieselFileEntity = TenantTx::run(&mut conn, tenant_id, |c| {
                    Ok(diesel::update(
                        files::table
                            .find(db_id)
                            .filter(files::scope.ne(OPEN_FILE_SCOPE))
                            .filter(files::tenant_id.eq(tenant_id)),
                    )
                    .set(update)
                    .returning(DieselFileEntity::as_returning())
                    .get_result(c)?)
                })?;

                Ok(FileEntity::from(updated))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update_uploaded_parts(
        &self,
        id: Uuid,
        uploaded_parts: i32,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query("file_repository.diesel.update_uploaded_parts", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                if let Some(tenant_id) = file_tenant(&mut conn, db_id)? {
                    TenantTx::run(&mut conn, tenant_id, |c| {
                        Ok(diesel::update(
                            files::table
                                .find(db_id)
                                .filter(files::scope.ne(OPEN_FILE_SCOPE))
                                .filter(files::tenant_id.eq(tenant_id)),
                        )
                        .set((
                            files::uploaded_parts.eq(Some(uploaded_parts)),
                            files::upload_status.eq(ModelUploadStatus::Uploading),
                        ))
                        .execute(c)?)
                    })?;
                }

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query("file_repository.diesel.soft_delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                if let Some(tenant_id) = file_tenant(&mut conn, db_id)? {
                    TenantTx::run(&mut conn, tenant_id, |c| {
                        Ok(diesel::update(
                            files::table
                                .find(db_id)
                                .filter(files::scope.ne(OPEN_FILE_SCOPE))
                                .filter(files::tenant_id.eq(tenant_id)),
                        )
                        .set(files::deleted_at.eq(Some(crate::db_types::as_db_time(Utc::now()))))
                        .execute(c)?)
                    })?;
                }

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list(
        &self,
        filter: FileFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.diesel.list", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let mut query = files::table
                    .filter(files::scope.ne(OPEN_FILE_SCOPE))
                    .filter(files::deleted_at.is_null())
                    .into_boxed();

                if let Some(tenant_id) = filter.tenant_id {
                    query = query.filter(files::tenant_id.eq(tenant_id));
                }

                if let Some(uploader_id) = filter.uploader_id {
                    query = query.filter(files::uploader_id.eq(uploader_id));
                }

                if let Some(ref bucket) = filter.bucket {
                    query = query.filter(files::bucket.eq(bucket.clone()));
                }

                if let Some(ref status) = filter.upload_status {
                    let s = match status.as_str() {
                        "pending" => ModelUploadStatus::Pending,
                        "uploading" => ModelUploadStatus::Uploading,
                        "completed" => ModelUploadStatus::Completed,
                        "failed" => ModelUploadStatus::Failed,
                        _ => ModelUploadStatus::Pending,
                    };
                    query = query.filter(files::upload_status.eq(s));
                }

                // Count total
                let total_query = files::table
                    .filter(files::scope.ne(OPEN_FILE_SCOPE))
                    .filter(files::deleted_at.is_null())
                    .into_boxed();

                // Clone filters for count query
                let mut count_query = total_query;
                if let Some(tenant_id) = filter.tenant_id {
                    count_query = count_query.filter(files::tenant_id.eq(tenant_id));
                }
                if let Some(uploader_id) = filter.uploader_id {
                    count_query = count_query.filter(files::uploader_id.eq(uploader_id));
                }
                if let Some(ref bucket) = filter.bucket {
                    count_query = count_query.filter(files::bucket.eq(bucket.clone()));
                }

                // Get paginated results
                let offset = (pagination.page.saturating_sub(1)) * pagination.page_size;
                let read = |c: &mut diesel::PgConnection| {
                    let total: i64 = count_query.count().get_result(c)?;
                    let items: Vec<DieselFileEntity> = query
                        .order(files::created_at.desc())
                        .offset(offset as i64)
                        .limit(pagination.page_size as i64)
                        .select(DieselFileEntity::as_select())
                        .load(c)?;
                    Ok((total, items))
                };
                // Tenant-scoped when the filter names the tenant; operator / uploader listings are system reads.
                let (total, items) = match filter.tenant_id {
                    Some(tenant_id) => TenantTx::run(&mut conn, tenant_id, read)?,
                    None => TenantTx::run_system(&mut conn, SystemScope::OpsReadonly, read)?,
                };

                Ok(PagedResult {
                    items: items.into_iter().map(FileEntity::from).collect(),
                    total,
                    page: pagination.page,
                    page_size: pagination.page_size,
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list_by_uploader(
        &self,
        uploader_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.diesel.list_by_uploader", async move {
            self.list(
                FileFilter {
                    tenant_id: None,
                    uploader_id: Some(uploader_id),
                    bucket: None,
                    upload_status: None,
                },
                pagination,
            )
            .await
        })
        .await
    }
}
