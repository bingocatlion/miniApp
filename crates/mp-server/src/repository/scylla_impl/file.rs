//! ScyllaDB File Repository 原生实现
//!
//! 使用独立 CQL 表存储文件元数据，充分利用 ScyllaDB 的列存查询能力。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::{DeserializeRow, SerializeRow};
use uuid::Uuid;

use crate::repository::{
    file_repository_slow_query_threshold, log_file_repository_slow_operation,
    AttachmentEncryptType, FileContentType, FileEntity, FileFilter, FileRepository, NewFileEntity,
    PagedResult, Pagination, RepositoryError, StorageMode, UpdateFileEntity, UploadStatus,
};

/// ScyllaDB File Repository
#[derive(Clone)]
pub struct ScyllaFileRepository {
    session: Arc<Session>,
}

/// CQL 查询行映射 — 使用 derive 宏支持超过 16 列
#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct FileRow {
    id: Uuid,
    tenant_id: Uuid,
    uploader_id: i64,
    file_id: String,
    original_name: String,
    file_size: i64,
    md5_hash: String,
    mime_type: Option<String>,
    encrypt_type: String,
    content_type: String,
    storage_mode: String,
    bucket: String,
    storage_path: String,
    is_multipart: Option<bool>,
    multipart_upload_id: Option<String>,
    total_parts: Option<i32>,
    uploaded_parts: Option<i32>,
    upload_status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
    encryption_key: Option<String>,
    media_role: Option<String>,
    relation_flags: Option<i32>,
    variant_type: Option<String>,
    variant_param_hash: Option<i64>,
    source_uuid: Option<String>,
    source_file_id: Option<String>,
    cover_file_id: Option<String>,
    cover_params_json: Option<String>,
    media_metadata_json: Option<String>,
    processing_status: Option<String>,
    processing_error_json: Option<String>,
}

/// INSERT 参数 — 使用 derive 宏支持超过 16 列
#[derive(SerializeRow)]
#[scylla(crate = scylla)]
struct NewFileRow {
    id: Uuid,
    tenant_id: Uuid,
    uploader_id: i64,
    file_id: String,
    original_name: String,
    file_size: i64,
    md5_hash: String,
    mime_type: Option<String>,
    encrypt_type: String,
    content_type: String,
    storage_mode: String,
    bucket: String,
    storage_path: String,
    is_multipart: Option<bool>,
    multipart_upload_id: Option<String>,
    total_parts: Option<i32>,
    uploaded_parts: Option<i32>,
    upload_status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
    encryption_key: Option<String>,
    media_role: Option<String>,
    relation_flags: Option<i32>,
    variant_type: Option<String>,
    variant_param_hash: Option<i64>,
    source_uuid: Option<String>,
    source_file_id: Option<String>,
    cover_file_id: Option<String>,
    cover_params_json: Option<String>,
    media_metadata_json: Option<String>,
    processing_status: Option<String>,
    processing_error_json: Option<String>,
}

/// UPDATE 参数 — 避免 Scylla tuple SerializeRow 的 16 字段上限
#[derive(SerializeRow)]
#[scylla(crate = scylla)]
struct UpdateFileRow {
    storage_path: String,
    uploaded_parts: Option<i32>,
    upload_status: String,
    completed_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
    media_role: Option<String>,
    relation_flags: Option<i32>,
    variant_type: Option<String>,
    variant_param_hash: Option<i64>,
    source_uuid: Option<String>,
    source_file_id: Option<String>,
    cover_file_id: Option<String>,
    cover_params_json: Option<String>,
    media_metadata_json: Option<String>,
    processing_status: Option<String>,
    processing_error_json: Option<String>,
    id: Uuid,
}

const SELECT_COLUMNS: &str = "id, tenant_id, uploader_id, file_id, original_name, \
    file_size, md5_hash, mime_type, encrypt_type, content_type, storage_mode, \
    bucket, storage_path, is_multipart, multipart_upload_id, total_parts, \
    uploaded_parts, upload_status, created_at, updated_at, completed_at, \
    deleted_at, encryption_key, media_role, relation_flags, variant_type, \
    variant_param_hash, source_uuid, source_file_id, cover_file_id, \
    cover_params_json, media_metadata_json, processing_status, processing_error_json";

impl ScyllaFileRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    /// 初始化 files 表结构
    pub async fn init_schema(session: &Session) -> Result<(), RepositoryError> {
        session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS files (\
                    id uuid PRIMARY KEY,\
                    tenant_id uuid,\
                    uploader_id bigint,\
                    file_id text,\
                    original_name text,\
                    file_size bigint,\
                    md5_hash text,\
                    mime_type text,\
                    encrypt_type text,\
                    content_type text,\
                    storage_mode text,\
                    bucket text,\
                    storage_path text,\
                    is_multipart boolean,\
                    multipart_upload_id text,\
                    total_parts int,\
                    uploaded_parts int,\
                    upload_status text,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    completed_at timestamp,\
                    deleted_at timestamp,\
                    encryption_key text,\
                    media_role text,\
                    relation_flags int,\
                    variant_type text,\
                    variant_param_hash bigint,\
                    source_uuid text,\
                    source_file_id text,\
                    cover_file_id text,\
                    cover_params_json text,\
                    media_metadata_json text,\
                    processing_status text,\
                    processing_error_json text\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    fn row_to_entity(row: FileRow) -> Option<FileEntity> {
        if row.deleted_at.is_some() {
            return None;
        }

        let encrypt_type =
            serde_json::from_str::<AttachmentEncryptType>(&format!("\"{}\"", row.encrypt_type))
                .unwrap_or(AttachmentEncryptType::None);

        let content_type =
            serde_json::from_str::<FileContentType>(&format!("\"{}\"", row.content_type))
                .unwrap_or(FileContentType::Unknown);

        let storage_mode =
            serde_json::from_str::<StorageMode>(&format!("\"{}\"", row.storage_mode))
                .unwrap_or(StorageMode::Local);

        let upload_status =
            serde_json::from_str::<UploadStatus>(&format!("\"{}\"", row.upload_status))
                .unwrap_or(UploadStatus::Pending);

        Some(FileEntity {
            id: row.id,
            tenant_id: row.tenant_id,
            uploader_id: row.uploader_id,
            file_id: row.file_id,
            original_name: row.original_name,
            file_size: row.file_size,
            md5_hash: row.md5_hash,
            mime_type: row.mime_type,
            encrypt_type,
            encryption_key: row.encryption_key,
            content_type,
            storage_mode,
            bucket: row.bucket,
            storage_path: row.storage_path,
            is_multipart: row.is_multipart,
            multipart_upload_id: row.multipart_upload_id,
            total_parts: row.total_parts,
            uploaded_parts: row.uploaded_parts,
            upload_status,
            created_at: row.created_at,
            updated_at: row.updated_at,
            completed_at: row.completed_at,
            deleted_at: row.deleted_at,
            media_role: row.media_role,
            relation_flags: row.relation_flags,
            variant_type: row.variant_type,
            variant_param_hash: row.variant_param_hash,
            source_uuid: row.source_uuid,
            source_file_id: row.source_file_id,
            cover_file_id: row.cover_file_id,
            cover_params_json: row.cover_params_json,
            media_metadata_json: row.media_metadata_json,
            processing_status: row.processing_status,
            processing_error_json: row.processing_error_json,
        })
    }

    fn matches_filter(entity: &FileEntity, filter: &FileFilter) -> bool {
        if let Some(tenant_id) = filter.tenant_id {
            if entity.tenant_id != tenant_id {
                return false;
            }
        }
        if let Some(uploader_id) = filter.uploader_id {
            if entity.uploader_id != uploader_id {
                return false;
            }
        }
        if let Some(ref bucket) = filter.bucket {
            if entity.bucket != *bucket {
                return false;
            }
        }
        if let Some(ref upload_status) = filter.upload_status {
            if entity.upload_status.as_str() != upload_status.as_str() {
                return false;
            }
        }
        true
    }

    /// 枚举转存储字符串 (serde snake_case)
    fn enum_to_str<T: serde::Serialize>(v: &T) -> String {
        serde_json::to_value(v)
            .ok()
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_file_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            file_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl FileRepository for ScyllaFileRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.find_by_id", async move {
            let query = format!("SELECT {} FROM files WHERE id = ?", SELECT_COLUMNS);

            let result = self
                .session
                .query_unpaged(query.as_str(), (id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            if let Some(row) = rows
                .maybe_first_row::<FileRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                return Ok(Self::row_to_entity(row));
            }
            Ok(None)
        })
        .await
    }

    async fn find_by_file_id(&self, file_id: &str) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.find_by_file_id", async move {
            let query = format!(
                "SELECT {} FROM files WHERE file_id = ? ALLOW FILTERING",
                SELECT_COLUMNS
            );

            let result = self
                .session
                .query_unpaged(query.as_str(), (file_id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            for row in rows
                .rows::<FileRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(entity) = Self::row_to_entity(row) {
                    return Ok(Some(entity));
                }
            }
            Ok(None)
        })
        .await
    }

    async fn find_by_md5(
        &self,
        tenant_id: Uuid,
        bucket: &str,
        md5: &str,
    ) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.find_by_md5", async move {
            let query = format!(
                "SELECT {} FROM files WHERE tenant_id = ? AND bucket = ? AND md5_hash = ? AND upload_status = ? ALLOW FILTERING",
                SELECT_COLUMNS
            );

            let result = self
                .session
                .query_unpaged(query.as_str(), (tenant_id, bucket, md5, "completed"))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            for row in rows
                .rows::<FileRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(entity) = Self::row_to_entity(row) {
                    return Ok(Some(entity));
                }
            }
            Ok(None)
        })
        .await
    }

    async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.create", async move {
            let now = Utc::now();

            let query = format!(
                "INSERT INTO files ({}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                SELECT_COLUMNS
            );

        let encrypt_type_str = Self::enum_to_str(&file.encrypt_type);
        let content_type_str = Self::enum_to_str(&file.content_type);
        let storage_mode_str = Self::enum_to_str(&file.storage_mode);
        let upload_status_str = Self::enum_to_str(&file.upload_status);

        let params = NewFileRow {
            id: file.id,
            tenant_id: file.tenant_id,
            uploader_id: file.uploader_id,
            file_id: file.file_id.clone(),
            original_name: file.original_name.clone(),
            file_size: file.file_size,
            md5_hash: file.md5_hash.clone(),
            mime_type: file.mime_type.clone(),
            encrypt_type: encrypt_type_str,
            content_type: content_type_str,
            storage_mode: storage_mode_str,
            bucket: file.bucket.clone(),
            storage_path: file.storage_path.clone(),
            is_multipart: file.is_multipart,
            multipart_upload_id: file.multipart_upload_id.clone(),
            total_parts: file.total_parts,
            uploaded_parts: file.uploaded_parts,
            upload_status: upload_status_str,
            created_at: now,
            updated_at: now,
            completed_at: None,
            deleted_at: None,
            encryption_key: file.encryption_key.clone(),
            media_role: file.media_role.clone(),
            relation_flags: file.relation_flags,
            variant_type: file.variant_type.clone(),
            variant_param_hash: file.variant_param_hash,
            source_uuid: file.source_uuid.clone(),
            source_file_id: file.source_file_id.clone(),
            cover_file_id: file.cover_file_id.clone(),
            cover_params_json: file.cover_params_json.clone(),
            media_metadata_json: file.media_metadata_json.clone(),
            processing_status: file.processing_status.clone(),
            processing_error_json: file.processing_error_json.clone(),
        };

        self.session
            .query_unpaged(query.as_str(), params)
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(FileEntity {
                id: file.id,
                tenant_id: file.tenant_id,
                uploader_id: file.uploader_id,
                file_id: file.file_id,
                original_name: file.original_name,
                file_size: file.file_size,
                md5_hash: file.md5_hash,
                mime_type: file.mime_type,
                encrypt_type: file.encrypt_type,
                encryption_key: file.encryption_key,
                content_type: file.content_type,
                storage_mode: file.storage_mode,
                bucket: file.bucket,
                storage_path: file.storage_path,
                is_multipart: file.is_multipart,
                multipart_upload_id: file.multipart_upload_id,
                total_parts: file.total_parts,
                uploaded_parts: file.uploaded_parts,
                upload_status: file.upload_status,
                created_at: now,
                updated_at: now,
                completed_at: None,
                deleted_at: None,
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
            })
        })
        .await
    }

    async fn update(
        &self,
        id: Uuid,
        update: UpdateFileEntity,
    ) -> Result<FileEntity, RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.update", async move {
            let existing = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound(format!("File {} not found", id)))?;

        let now = Utc::now();
        let new_storage_path = update.storage_path.unwrap_or(existing.storage_path);
        let new_uploaded_parts = update.uploaded_parts.or(existing.uploaded_parts);
        let new_upload_status = update.upload_status.unwrap_or(existing.upload_status);
        let new_completed_at = update.completed_at.or(existing.completed_at);
        let new_deleted_at = update.deleted_at.or(existing.deleted_at);
        let new_media_role = update.media_role.or(existing.media_role);
        let new_relation_flags = update.relation_flags.or(existing.relation_flags);
        let new_variant_type = update.variant_type.or(existing.variant_type);
        let new_variant_param_hash = update.variant_param_hash.or(existing.variant_param_hash);
        let new_source_uuid = update.source_uuid.or(existing.source_uuid);
        let new_source_file_id = update.source_file_id.or(existing.source_file_id);
        let new_cover_file_id = update.cover_file_id.or(existing.cover_file_id);
        let new_cover_params_json = update.cover_params_json.or(existing.cover_params_json);
        let new_media_metadata_json = update.media_metadata_json.or(existing.media_metadata_json);
        let new_processing_status = update.processing_status.or(existing.processing_status);
        let new_processing_error_json = update
            .processing_error_json
            .or(existing.processing_error_json);

        let upload_status_str = Self::enum_to_str(&new_upload_status);

        let query = "UPDATE files SET storage_path = ?, uploaded_parts = ?, \
                     upload_status = ?, completed_at = ?, deleted_at = ?, updated_at = ?, \
                     media_role = ?, relation_flags = ?, variant_type = ?, variant_param_hash = ?, \
                     source_uuid = ?, source_file_id = ?, cover_file_id = ?, cover_params_json = ?, \
                     media_metadata_json = ?, processing_status = ?, processing_error_json = ? \
                     WHERE id = ?";

        self.session
            .query_unpaged(
                query,
                UpdateFileRow {
                    storage_path: new_storage_path.clone(),
                    uploaded_parts: new_uploaded_parts,
                    upload_status: upload_status_str,
                    completed_at: new_completed_at,
                    deleted_at: new_deleted_at,
                    updated_at: now,
                    media_role: new_media_role.clone(),
                    relation_flags: new_relation_flags,
                    variant_type: new_variant_type.clone(),
                    variant_param_hash: new_variant_param_hash,
                    source_uuid: new_source_uuid.clone(),
                    source_file_id: new_source_file_id.clone(),
                    cover_file_id: new_cover_file_id.clone(),
                    cover_params_json: new_cover_params_json.clone(),
                    media_metadata_json: new_media_metadata_json.clone(),
                    processing_status: new_processing_status.clone(),
                    processing_error_json: new_processing_error_json.clone(),
                    id,
                },
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(FileEntity {
                id: existing.id,
                tenant_id: existing.tenant_id,
                uploader_id: existing.uploader_id,
                file_id: existing.file_id,
                original_name: existing.original_name,
                file_size: existing.file_size,
                md5_hash: existing.md5_hash,
                mime_type: existing.mime_type,
                encrypt_type: existing.encrypt_type,
                encryption_key: existing.encryption_key,
                content_type: existing.content_type,
                storage_mode: existing.storage_mode,
                bucket: existing.bucket,
                storage_path: new_storage_path,
                is_multipart: existing.is_multipart,
                multipart_upload_id: existing.multipart_upload_id,
                total_parts: existing.total_parts,
                uploaded_parts: new_uploaded_parts,
                upload_status: new_upload_status,
                created_at: existing.created_at,
                updated_at: now,
                completed_at: new_completed_at,
                deleted_at: new_deleted_at,
                media_role: new_media_role,
                relation_flags: new_relation_flags,
                variant_type: new_variant_type,
                variant_param_hash: new_variant_param_hash,
                source_uuid: new_source_uuid,
                source_file_id: new_source_file_id,
                cover_file_id: new_cover_file_id,
                cover_params_json: new_cover_params_json,
                media_metadata_json: new_media_metadata_json,
                processing_status: new_processing_status,
                processing_error_json: new_processing_error_json,
            })
        })
        .await
    }

    async fn update_uploaded_parts(&self, id: Uuid, count: i32) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "file_repository.scylladb.update_uploaded_parts",
            async move {
                let now = Utc::now();
                let query =
                    "UPDATE files SET uploaded_parts = ?, upload_status = ?, updated_at = ? \
                             WHERE id = ?";

                self.session
                    .query_unpaged(query, (count, "uploading", now, id))
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                Ok(())
            },
        )
        .await
    }

    async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.soft_delete", async move {
            let now = Utc::now();
            let query = "UPDATE files SET deleted_at = ?, updated_at = ? WHERE id = ?";

            self.session
                .query_unpaged(query, (now, now, id))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn list(
        &self,
        filter: FileFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.list", async move {
            let query = format!("SELECT {} FROM files ALLOW FILTERING", SELECT_COLUMNS);

            let result = self
                .session
                .query_unpaged(query.as_str(), &[])
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut items = Vec::new();
            for row in rows
                .rows::<FileRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(entity) = Self::row_to_entity(row) {
                    if Self::matches_filter(&entity, &filter) {
                        items.push(entity);
                    }
                }
            }

            items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
            let total = items.len() as i64;
            let offset = pagination.offset() as usize;
            let paged = if offset < items.len() {
                items
                    .into_iter()
                    .skip(offset)
                    .take(pagination.page_size as usize)
                    .collect()
            } else {
                Vec::new()
            };

            Ok(PagedResult::new(paged, total, &pagination))
        })
        .await
    }

    async fn list_by_uploader(
        &self,
        uploader_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        self.observe_slow_query("file_repository.scylladb.list_by_uploader", async move {
            self.list(
                FileFilter {
                    uploader_id: Some(uploader_id),
                    ..Default::default()
                },
                pagination,
            )
            .await
        })
        .await
    }
}
