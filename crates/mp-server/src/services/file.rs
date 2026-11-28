#![allow(dead_code)]

//! 文件服务层
//!
//! 处理文件上传、下载、分片上传等业务逻辑

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
#[cfg(feature = "database")]
use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

use crate::audit::AuditLogManager;
use crate::config::{BucketPolicy, FileSystemConfig, StorageModeConfig};
use crate::errors::{AppError, ErrorCode};
use crate::models::file::*;
use crate::storage::{PartInfo as StoragePartInfo, StorageBackend, StorageError};

use crate::repository as repo_entities;
#[cfg(feature = "database")]
use crate::repository::{FileFilter, FileRepository, Pagination};
use crate::repository::{PagedResult, RepositoryError};

/// Media lifecycle hook (backend-copy-plan §9).
///
/// IM media-message side effects plug in here instead of `FileService` depending on messaging; the
/// default build uses [`NoopMediaHook`]. Upstream `file.rs` carries no `message_id` hook today, so the
/// seam is currently only invoked after a file is deleted.
pub trait MediaHook: Send + Sync {
    /// Called after a file object and its record have been deleted.
    fn on_file_deleted(&self, _user_id: i64, _file_id: &str) {}
}

/// Default no-op [`MediaHook`].
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopMediaHook;

impl MediaHook for NoopMediaHook {}

/// 文件服务
pub struct FileService {
    storage: Arc<dyn StorageBackend>,
    config: FileSystemConfig,
    #[cfg(feature = "database")]
    repository: Arc<dyn FileRepository>,
    audit_manager: Option<Arc<AuditLogManager>>,
    media_hook: Arc<dyn MediaHook>,
}

/// Value of the 8-byte app slot in file ids issued by this deployment (`server.default_app_id`).
///
/// Legacy upstream ids carried the IM app id there; files are now isolated by `files.tenant_id`.
pub fn file_id_namespace() -> i64 {
    crate::config::get_default_app_id()
}

impl FileService {
    /// 创建新的文件服务 (带数据库仓储)
    #[cfg(feature = "database")]
    pub fn new(
        storage: Arc<dyn StorageBackend>,
        config: FileSystemConfig,
        repository: Arc<dyn FileRepository>,
        audit_manager: Option<Arc<AuditLogManager>>,
    ) -> Self {
        Self {
            storage,
            config,
            repository,
            audit_manager,
            media_hook: Arc::new(NoopMediaHook),
        }
    }

    /// 创建新的文件服务 (不带仓储，纯存储模式)
    #[cfg(not(feature = "database"))]
    pub fn new<T>(
        storage: Arc<dyn StorageBackend>,
        config: FileSystemConfig,
        _repository: T,
        audit_manager: Option<Arc<AuditLogManager>>,
    ) -> Self
    where
        T: Send + Sync + 'static,
    {
        Self {
            storage,
            config,
            audit_manager,
            media_hook: Arc::new(NoopMediaHook),
        }
    }

    /// Replace the media lifecycle hook (IM installs its implementation here).
    pub fn with_media_hook(mut self, media_hook: Arc<dyn MediaHook>) -> Self {
        self.media_hook = media_hook;
        self
    }

    /// 初始化存储
    pub async fn init(&self) -> Result<(), AppError> {
        self.storage
            .init()
            .await
            .map_err(|e| AppError::with_message(ErrorCode::ServiceUnavailable, e.to_string()))
    }

    /// 就绪探针：对第一个配置的桶做一次 `exists` 往返（对象不存在也算可达）。
    pub async fn storage_health(&self) -> Result<(), String> {
        let bucket = match self.config.storage_mode {
            StorageModeConfig::Local => self.config.local.buckets.first(),
            _ => self.config.s3.buckets.first(),
        }
        .map(|b| b.name.clone())
        .ok_or_else(|| "no bucket configured".to_string())?;
        self.storage
            .exists(&bucket, ".probe")
            .await
            .map(|_| ())
            .map_err(|_| "storage backend unavailable".to_string())
    }

    /// 获取文件系统配置 (用于客户端)
    pub fn get_fs_config(&self) -> FsConfigResponse {
        FsConfigResponse {
            storage_mode: match self.config.storage_mode {
                StorageModeConfig::Local => "local".to_string(),
                StorageModeConfig::ProxyS3 => "proxy_s3".to_string(),
                StorageModeConfig::DirectS3 => "direct_s3".to_string(),
            },
            max_file_size: self.config.upload.max_file_size,
            allowed_mime_types: self.config.upload.allowed_mime_types.clone(),
            multipart_threshold: self.config.upload.multipart_threshold,
            file_id_namespace: file_id_namespace(),
            buckets: match self.config.storage_mode {
                StorageModeConfig::Local => self
                    .config
                    .local
                    .buckets
                    .iter()
                    .map(|b| BucketInfo {
                        name: b.name.clone(),
                        policy: format!("{:?}", b.policy).to_lowercase(),
                    })
                    .collect(),
                _ => self
                    .config
                    .s3
                    .buckets
                    .iter()
                    .map(|b| BucketInfo {
                        name: b.name.clone(),
                        policy: format!("{:?}", b.policy).to_lowercase(),
                    })
                    .collect(),
            },
        }
    }

    fn validate_client_file_id(
        &self,
        bucket: &str,
        client_file_id: &str,
        expected_encrypt_type: AttachmentEncryptType,
        expected_content_type: FileContentType,
    ) -> Result<(), AppError> {
        let trimmed = client_file_id.trim();
        if trimmed.is_empty() {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "client_file_id is required",
            ));
        }
        let raw = URL_SAFE_NO_PAD.decode(trimmed).map_err(|_| {
            AppError::with_message(
                ErrorCode::InvalidParams,
                "invalid client_file_id format (expected base64url)",
            )
        })?;
        if raw.len() != 48 && raw.len() != 78 {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "invalid client_file_id length (expected 48-byte V4 or 78-byte V5 payload)",
            ));
        }
        let (_ts, id_app_id, _hash, id_encrypt_type, id_content_type, id_bucket_fp, _uuid) =
            parse_file_id(trimmed).ok_or_else(|| {
                AppError::with_message(ErrorCode::InvalidParams, "invalid client_file_id value")
            })?;
        // The 8-byte app slot of the file id is a fixed namespace (f2 task 6.15): files are isolated by
        // `files.tenant_id`, and the slot only has to match what this deployment issues.
        if id_app_id != file_id_namespace() {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "client_file_id namespace mismatch",
            ));
        }
        if id_encrypt_type.as_u8() != expected_encrypt_type.as_u8() {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "client_file_id encrypt_type mismatch",
            ));
        }
        if id_content_type.as_u8() != expected_content_type.as_u8() {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "client_file_id content_type mismatch",
            ));
        }
        let expected_bucket_fp = bucket_fingerprint(bucket);
        if id_bucket_fp != expected_bucket_fp {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "client_file_id bucket mismatch",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "database")]
    fn media_relation_from_id(file_id: &str) -> FileMediaRelationDto {
        let Some(meta) = parse_file_id_meta(file_id) else {
            return FileMediaRelationDto::default();
        };
        if meta.format != FileIdFormat::SdkV5Media {
            return FileMediaRelationDto::default();
        }

        FileMediaRelationDto {
            media_role: meta.media_role,
            relation_flags: meta.relation_flags,
            variant_type: meta.variant_type,
            variant_param_hash: meta.variant_param_hash,
            source_uuid: meta.source_uuid,
            source_file_id: None,
            cover_file_id: None,
            cover_params_json: None,
        }
    }

    #[cfg(feature = "database")]
    fn merge_media_relation(
        file_id: &str,
        requested: Option<FileMediaRelationDto>,
    ) -> Result<FileMediaRelationDto, AppError> {
        let mut relation = Self::media_relation_from_id(file_id);
        let Some(requested) = requested else {
            return Ok(relation);
        };

        if let (Some(encoded), Some(requested)) = (relation.media_role, requested.media_role) {
            if encoded != requested {
                return Err(AppError::with_message(
                    ErrorCode::InvalidParams,
                    "media_relation media_role mismatch with client_file_id",
                ));
            }
        } else if relation.media_role.is_none() {
            relation.media_role = requested.media_role;
        }

        if let (Some(encoded), Some(requested)) =
            (relation.relation_flags, requested.relation_flags)
        {
            if encoded != requested {
                return Err(AppError::with_message(
                    ErrorCode::InvalidParams,
                    "media_relation relation_flags mismatch with client_file_id",
                ));
            }
        } else if relation.relation_flags.is_none() {
            relation.relation_flags = requested.relation_flags;
        }

        if let (Some(encoded), Some(requested)) = (relation.variant_type, requested.variant_type) {
            if encoded != requested {
                return Err(AppError::with_message(
                    ErrorCode::InvalidParams,
                    "media_relation variant_type mismatch with client_file_id",
                ));
            }
        } else if relation.variant_type.is_none() {
            relation.variant_type = requested.variant_type;
        }

        if let (Some(encoded), Some(requested)) =
            (relation.variant_param_hash, requested.variant_param_hash)
        {
            if encoded != requested {
                return Err(AppError::with_message(
                    ErrorCode::InvalidParams,
                    "media_relation variant_param_hash mismatch with client_file_id",
                ));
            }
        } else if relation.variant_param_hash.is_none() {
            relation.variant_param_hash = requested.variant_param_hash;
        }

        if let (Some(encoded), Some(requested)) = (&relation.source_uuid, &requested.source_uuid) {
            if encoded != requested {
                return Err(AppError::with_message(
                    ErrorCode::InvalidParams,
                    "media_relation source_uuid mismatch with client_file_id",
                ));
            }
        } else if relation.source_uuid.is_none() {
            relation.source_uuid = requested.source_uuid;
        }

        relation.source_file_id = requested.source_file_id;
        relation.cover_file_id = requested.cover_file_id;
        relation.cover_params_json = requested.cover_params_json;
        Ok(relation)
    }

    #[cfg(feature = "database")]
    fn media_metadata_json(
        metadata: &Option<FileMediaMetadataDto>,
    ) -> Result<Option<String>, AppError> {
        match metadata {
            Some(value) => serde_json::to_string(value)
                .map(Some)
                .map_err(|e| AppError::with_message(ErrorCode::InvalidParams, e.to_string())),
            None => Ok(None),
        }
    }

    #[cfg(feature = "database")]
    fn media_relation_entity_from_dto(
        relation: &FileMediaRelationDto,
        metadata_json: Option<String>,
    ) -> repo_entities::FileMediaRelationEntity {
        let processing_status = if relation.media_role == Some(FileMediaRole::Cover)
            && relation.source_file_id.is_none()
        {
            Some("pending_linked".to_string())
        } else if relation.media_role.is_some() || relation.variant_type.is_some() {
            Some("completed".to_string())
        } else {
            None
        };

        repo_entities::FileMediaRelationEntity {
            relation_flags: relation.relation_flags.map(|value| value as i32),
            source_file_id: relation.source_file_id.clone(),
            cover_file_id: relation.cover_file_id.clone(),
            cover_params_json: relation.cover_params_json.clone(),
            media_metadata_json: metadata_json,
            processing_status,
            processing_error_json: None,
        }
    }

    #[cfg(feature = "database")]
    async fn validate_media_relation(
        &self,
        tenant_id: Uuid,
        content_type: FileContentType,
        relation: &FileMediaRelationDto,
    ) -> Result<(), AppError> {
        const RELATION_FLAG_HAS_COVER: u32 = 1;
        let has_cover = relation
            .relation_flags
            .map(|flags| flags & RELATION_FLAG_HAS_COVER != 0)
            .unwrap_or(false);
        if !has_cover || content_type != FileContentType::Video {
            return Ok(());
        }

        let cover_file_id = relation.cover_file_id.as_deref().ok_or_else(|| {
            AppError::with_message(
                ErrorCode::InvalidParams,
                "media_cover_not_found: cover_file_id is required",
            )
        })?;
        let cover = self
            .repository
            .find_by_file_id(cover_file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| {
                AppError::with_message(
                    ErrorCode::InvalidParams,
                    "media_cover_not_found: cover file does not exist",
                )
            })?;

        if cover.deleted_at.is_some()
            || cover.tenant_id != tenant_id
            || cover.content_type != repo_entities::FileContentType::Image
            || cover.upload_status.as_str() != "completed"
            || cover.source_uuid.as_deref() != relation.source_uuid.as_deref()
        {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "invalid_media_relation: cover must be completed image with same tenant and source_uuid",
            ));
        }

        Ok(())
    }

    #[cfg(feature = "database")]
    async fn mark_linked_cover_completed(
        &self,
        tenant_id: Uuid,
        video_file_id: &str,
        content_type: FileContentType,
        relation: &FileMediaRelationDto,
    ) -> Result<(), AppError> {
        const RELATION_FLAG_HAS_COVER: u32 = 1;
        let has_cover = relation
            .relation_flags
            .map(|flags| flags & RELATION_FLAG_HAS_COVER != 0)
            .unwrap_or(false);
        if !has_cover || content_type != FileContentType::Video {
            return Ok(());
        }

        let Some(cover_file_id) = relation.cover_file_id.as_deref() else {
            return Ok(());
        };
        let Some(cover) = self
            .repository
            .find_by_file_id(cover_file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
        else {
            return Ok(());
        };
        if cover.tenant_id != tenant_id || cover.deleted_at.is_some() {
            return Ok(());
        }

        self.repository
            .update_media_relation(
                cover_file_id,
                repo_entities::FileMediaRelationEntity {
                    source_file_id: Some(video_file_id.to_string()),
                    processing_status: Some("completed".to_string()),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

        Ok(())
    }

    /// 清理超过 TTL 后仍未绑定到视频的封面文件。
    #[cfg(feature = "database")]
    pub async fn cleanup_pending_media_covers(
        &self,
        tenant_id: Uuid,
        ttl: chrono::Duration,
    ) -> Result<u64, AppError> {
        let cutoff = Utc::now() - ttl;
        let page = self
            .repository
            .list(
                FileFilter {
                    tenant_id: Some(tenant_id),
                    upload_status: Some("completed".to_string()),
                    ..Default::default()
                },
                Pagination::new(1, 10_000),
            )
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

        let mut removed = 0_u64;
        for file in page.items.into_iter().filter(|file| {
            file.deleted_at.is_none()
                && file.media_role.as_deref() == Some("cover")
                && file.processing_status.as_deref() == Some("pending_linked")
                && file.source_file_id.is_none()
                && file.created_at <= cutoff
        }) {
            self.storage
                .delete(&file.bucket, &file.file_id)
                .await
                .map_err(|e| self.map_storage_error(e))?;
            self.repository
                .soft_delete(file.id)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;
            removed = removed.saturating_add(1);
        }

        Ok(removed)
    }

    #[cfg(feature = "database")]
    fn relation_identity(
        relation: &FileMediaRelationDto,
    ) -> (Option<String>, Option<String>, Option<i64>, Option<String>) {
        (
            relation.media_role.map(|value| value.as_str().to_string()),
            relation
                .variant_type
                .map(|value| value.as_str().to_string()),
            relation.variant_param_hash.map(|value| value as i64),
            relation.source_uuid.clone(),
        )
    }

    #[cfg(feature = "database")]
    fn media_info_from_entity(file: &repo_entities::FileEntity) -> Result<FileMediaInfo, AppError> {
        let media_metadata = match file.media_metadata_json.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(
                serde_json::from_str::<FileMediaMetadataDto>(raw)
                    .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?,
            ),
            _ => None,
        };

        let media_relation = if file.media_role.is_some()
            || file.relation_flags.is_some()
            || file.variant_type.is_some()
            || file.variant_param_hash.is_some()
            || file.source_uuid.is_some()
            || file.source_file_id.is_some()
            || file.cover_file_id.is_some()
            || file.cover_params_json.is_some()
        {
            Some(FileMediaRelationDto {
                media_role: file.media_role.as_deref().and_then(|value| match value {
                    "original" => Some(FileMediaRole::Original),
                    "cover" => Some(FileMediaRole::Cover),
                    "thumbnail" => Some(FileMediaRole::Thumbnail),
                    "preview" => Some(FileMediaRole::Preview),
                    _ => None,
                }),
                relation_flags: file.relation_flags.map(|value| value as u32),
                variant_type: file.variant_type.as_deref().and_then(|value| match value {
                    "original" => Some(FileVariantType::Original),
                    "video_cover" => Some(FileVariantType::VideoCover),
                    "image_crop" => Some(FileVariantType::ImageCrop),
                    "image_compress" => Some(FileVariantType::ImageCompress),
                    "webm_first_frame_png" => Some(FileVariantType::WebmFirstFramePng),
                    "webm_frame_sequence" => Some(FileVariantType::WebmFrameSequence),
                    _ => None,
                }),
                variant_param_hash: file.variant_param_hash.map(|value| value as u64),
                source_uuid: file.source_uuid.clone(),
                source_file_id: file.source_file_id.clone(),
                cover_file_id: file.cover_file_id.clone(),
                cover_params_json: file.cover_params_json.clone(),
            })
        } else {
            None
        };

        Ok(FileMediaInfo {
            media_metadata,
            media_relation,
        })
    }

    /// 检验文件上传参数
    pub fn validate_upload(&self, size: u64, mime_type: Option<&str>) -> Result<(), AppError> {
        // 检查文件大小
        if !self.config.is_file_size_allowed(size) {
            return Err(AppError::with_message(
                ErrorCode::FileTooLarge,
                format!(
                    "File size {} exceeds maximum allowed size {}",
                    size, self.config.upload.max_file_size
                ),
            ));
        }

        // 检查 MIME 类型
        if let Some(mime) = mime_type {
            if !self.config.is_mime_type_allowed(mime) {
                return Err(AppError::with_message(
                    ErrorCode::FileTypeNotAllowed,
                    format!("MIME type {} is not allowed", mime),
                ));
            }
        }

        Ok(())
    }

    /// 上传文件
    pub async fn upload_file(
        &self,
        uploader_id: i64,
        tenant_id: Uuid,
        req: UploadRequest,
        data: Vec<u8>,
    ) -> Result<UploadResponse, AppError> {
        let size = data.len() as u64;

        // 推断 MIME 类型
        let mime_type = crate::storage::utils::guess_mime_type(&req.filename);

        // 验证上传
        self.validate_upload(size, mime_type.as_deref())?;

        // 推断内容类型
        let content_type = req.content_type.unwrap_or_else(|| {
            mime_type
                .as_ref()
                .map(|m| FileContentType::from_mime(m))
                .unwrap_or(FileContentType::Unknown)
        });

        self.validate_client_file_id(
            &req.bucket,
            &req.client_file_id,
            req.encrypt_type,
            content_type,
        )?;
        let file_id = req.client_file_id.trim().to_string();

        #[cfg(feature = "database")]
        let (media_metadata_json, relation_fields, relation_identity, media_relation) = {
            let requested_media_metadata = req.media_metadata.clone();
            let media_relation = Self::merge_media_relation(&file_id, req.media_relation.clone())?;
            self.validate_media_relation(tenant_id, content_type, &media_relation)
                .await?;
            let media_metadata_json = Self::media_metadata_json(&requested_media_metadata)?;
            let relation_fields =
                Self::media_relation_entity_from_dto(&media_relation, media_metadata_json.clone());
            let relation_identity = Self::relation_identity(&media_relation);
            (
                media_metadata_json,
                relation_fields,
                relation_identity,
                media_relation,
            )
        };

        // 上传到存储
        let result = self
            .storage
            .upload(&req.bucket, &file_id, data, mime_type.as_deref())
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 注意：不验证上传数据的MD5，因为上传的可能是加密后的数据
        // MD5 作为原始文件的标识符存储，用于秒传检测
        let stored_md5 = req.md5.clone().unwrap_or_else(|| result.md5.clone());

        // 保存到数据库
        #[cfg(feature = "database")]
        {
            let (media_role, variant_type, variant_param_hash, source_uuid) = relation_identity;
            let new_file = repo_entities::NewFileEntity {
                id: Uuid::new_v4(),
                tenant_id,
                uploader_id,
                file_id: file_id.clone(),
                original_name: req.filename.clone(),
                file_size: size as i64,
                md5_hash: stored_md5.clone(), // 使用原始文件的MD5，用于秒传检测
                mime_type: mime_type.clone(),
                encrypt_type: repo_entities::AttachmentEncryptType::from_u8(
                    req.encrypt_type.as_u8(),
                ),
                content_type: repo_entities::FileContentType::from_u8(content_type.as_u8()),
                storage_mode: repo_entities::StorageMode::Local,
                bucket: req.bucket.clone(),
                storage_path: result.path.clone(),
                is_multipart: Some(false),
                multipart_upload_id: None,
                total_parts: None,
                uploaded_parts: None,
                upload_status: repo_entities::UploadStatus::Completed,
                encryption_key: req.encryption_key.clone(), // 保存加密密钥
                media_role,
                relation_flags: relation_fields.relation_flags,
                variant_type,
                variant_param_hash,
                source_uuid,
                source_file_id: relation_fields.source_file_id,
                cover_file_id: relation_fields.cover_file_id,
                cover_params_json: relation_fields.cover_params_json,
                media_metadata_json,
                processing_status: relation_fields.processing_status,
                processing_error_json: relation_fields.processing_error_json,
            };

            self.repository
                .create(new_file)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

            self.mark_linked_cover_completed(tenant_id, &file_id, content_type, &media_relation)
                .await?;
        }

        Ok(UploadResponse {
            file_id: file_id.clone(),
            md5: stored_md5, // 返回原始文件MD5
            storage_path: result.path,
            file_size: size as i64,
            download_url: format!("/api/fs/download/{}", file_id),
        })
    }

    /// 下载文件
    pub async fn download_file(
        &self,
        _user_id: i64,
        file_id: &str,
        bucket: &str,
    ) -> Result<Vec<u8>, AppError> {
        self.storage
            .download(bucket, file_id)
            .await
            .map_err(|e| self.map_storage_error(e))
    }

    /// 流式下载文件
    pub async fn download_file_stream(
        &self,
        _user_id: i64,
        file_id: &str,
        bucket: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Send + Unpin>, AppError> {
        self.storage
            .download_stream(bucket, file_id)
            .await
            .map_err(|e| self.map_storage_error(e))
    }

    /// 范围下载文件
    pub async fn download_file_range(
        &self,
        _user_id: i64,
        file_id: &str,
        bucket: &str,
        start: i64,
        end: i64,
    ) -> Result<crate::storage::RangeDownloadResult, AppError> {
        self.storage
            .download_range(bucket, file_id, start as u64, Some(end as u64))
            .await
            .map_err(|e| self.map_storage_error(e))
    }

    /// 检查文件是否存在 (通过MD5，用于秒传)
    /// 返回 (file_id, encryption_key)
    #[cfg(feature = "database")]
    pub async fn check_by_md5(
        &self,
        tenant_id: Uuid,
        bucket: &str,
        md5: &str,
    ) -> Result<Option<(String, Option<String>)>, AppError> {
        match self.repository.find_by_md5(tenant_id, bucket, md5).await {
            Ok(Some(file)) => Ok(Some((file.file_id, file.encryption_key))),
            Ok(None) => Ok(None),
            Err(e) => Err(AppError::with_message(ErrorCode::General, e.to_string())),
        }
    }

    /// 检查文件是否存在 (通过MD5，用于秒传)。
    #[cfg(not(feature = "database"))]
    pub async fn check_by_md5(
        &self,
        _tenant_id: Uuid,
        _bucket: &str,
        _md5: &str,
    ) -> Result<Option<(String, Option<String>)>, AppError> {
        Err(AppError::with_message(
            ErrorCode::General,
            "check_by_md5 requires database feature",
        ))
    }

    /// 获取文件信息
    #[cfg(feature = "database")]
    pub async fn get_file_info(&self, file_id: &str) -> Result<FileInfo, AppError> {
        let file = self
            .repository
            .find_by_file_id(file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, file_id))?;
        let media_info = Self::media_info_from_entity(&file)?;

        // 手动转换 repo_entities::FileEntity 到 models::file::FileInfo
        let info = FileInfo {
            file_id: file.file_id,
            original_name: file.original_name,
            file_size: file.file_size,
            md5_hash: file.md5_hash,
            mime_type: file.mime_type,
            encrypt_type: AttachmentEncryptType::from_u8(file.encrypt_type.as_u8()),
            content_type: FileContentType::from_u8(file.content_type.as_u8()),
            upload_status: UploadStatus::from_str(file.upload_status.as_str()),
            download_url: Some(format!("/api/fs/download/{}", file_id)),
            created_at: file.created_at,
            media_metadata: media_info.media_metadata,
            media_relation: media_info.media_relation,
        };

        Ok(info)
    }

    /// 获取文件媒体信息。
    #[cfg(feature = "database")]
    pub async fn get_file_media_info(&self, file_id: &str) -> Result<FileMediaInfo, AppError> {
        let file = self
            .repository
            .find_by_file_id(file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, file_id))?;

        Self::media_info_from_entity(&file)
    }

    /// 获取文件媒体信息。
    #[cfg(not(feature = "database"))]
    pub async fn get_file_media_info(&self, _file_id: &str) -> Result<FileMediaInfo, AppError> {
        Ok(FileMediaInfo::default())
    }

    /// 获取文件信息。
    #[cfg(not(feature = "database"))]
    pub async fn get_file_info(&self, _file_id: &str) -> Result<FileInfo, AppError> {
        Err(AppError::with_message(
            ErrorCode::General,
            "get_file_info requires database feature",
        ))
    }

    /// 分页查询后台文件资产。
    #[cfg(feature = "database")]
    pub async fn list_admin_files(
        &self,
        tenant_id: Option<Uuid>,
        q: Option<&str>,
        status: Option<&str>,
        page: u32,
        page_size: u32,
    ) -> Result<PagedResult<repo_entities::FileEntity>, RepositoryError> {
        let pagination = Pagination::new(page.max(1), page_size.clamp(1, 200));
        let filter = FileFilter {
            tenant_id,
            upload_status: status
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            ..Default::default()
        };
        if let Some(raw_query) = q.map(str::trim).filter(|value| !value.is_empty()) {
            let needle = raw_query.to_lowercase();
            let scan_pagination = Pagination::new(1, 10_000);
            let mut matches = self
                .repository
                .list(filter, scan_pagination)
                .await?
                .items
                .into_iter()
                .filter(|file| {
                    file.file_id.to_lowercase().contains(&needle)
                        || file.original_name.to_lowercase().contains(&needle)
                        || file
                            .mime_type
                            .as_deref()
                            .unwrap_or_default()
                            .to_lowercase()
                            .contains(&needle)
                        || file.bucket.to_lowercase().contains(&needle)
                        || file.md5_hash.to_lowercase().contains(&needle)
                })
                .collect::<Vec<_>>();
            let total = matches.len() as i64;
            let offset = pagination.offset() as usize;
            let items = if offset < matches.len() {
                matches
                    .drain(offset..)
                    .take(pagination.page_size as usize)
                    .collect()
            } else {
                Vec::new()
            };
            return Ok(PagedResult::new(items, total, &pagination));
        }
        self.repository.list(filter, pagination).await
    }

    /// 在未启用数据库时拒绝后台文件资产查询，避免返回伪造空列表。
    #[cfg(not(feature = "database"))]
    pub async fn list_admin_files(
        &self,
        _tenant_id: Option<Uuid>,
        _q: Option<&str>,
        _status: Option<&str>,
        _page: u32,
        _page_size: u32,
    ) -> Result<PagedResult<repo_entities::FileEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "list_admin_files requires database feature".to_string(),
        ))
    }

    /// 分页查询后台上传任务。
    #[cfg(feature = "database")]
    pub async fn list_admin_file_uploads(
        &self,
        tenant_id: Option<Uuid>,
        file_id: Option<&str>,
        status: Option<&str>,
        page: u32,
        page_size: u32,
    ) -> Result<PagedResult<repo_entities::FileEntity>, RepositoryError> {
        let pagination = Pagination::new(page.max(1), page_size.clamp(1, 200));
        let filter = FileFilter {
            tenant_id,
            upload_status: status
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            ..Default::default()
        };
        let raw_file_id = file_id.map(str::trim).filter(|value| !value.is_empty());

        if let Some(needle) = raw_file_id {
            let scan_pagination = Pagination::new(1, 10_000);
            let mut matches = self
                .repository
                .list(filter, scan_pagination)
                .await?
                .items
                .into_iter()
                .filter(|file| file.file_id.contains(needle))
                .collect::<Vec<_>>();
            let total = matches.len() as i64;
            let offset = pagination.offset() as usize;
            let items = if offset < matches.len() {
                matches
                    .drain(offset..)
                    .take(pagination.page_size as usize)
                    .collect()
            } else {
                Vec::new()
            };
            return Ok(PagedResult::new(items, total, &pagination));
        }

        self.repository.list(filter, pagination).await
    }

    /// 在未启用数据库时拒绝后台上传任务查询，避免返回伪造空列表。
    #[cfg(not(feature = "database"))]
    pub async fn list_admin_file_uploads(
        &self,
        _tenant_id: Option<Uuid>,
        _file_id: Option<&str>,
        _status: Option<&str>,
        _page: u32,
        _page_size: u32,
    ) -> Result<PagedResult<repo_entities::FileEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "list_admin_file_uploads requires database feature".to_string(),
        ))
    }

    /// 分页查询后台文件安全风险。
    #[cfg(feature = "database")]
    pub async fn list_admin_file_security(
        &self,
        tenant_id: Option<Uuid>,
        risk: Option<&str>,
        page: u32,
        page_size: u32,
    ) -> Result<PagedResult<repo_entities::FileEntity>, RepositoryError> {
        let pagination = Pagination::new(page.max(1), page_size.clamp(1, 200));
        let scan_pagination = Pagination::new(1, 10_000);
        let filter = FileFilter {
            tenant_id,
            ..Default::default()
        };
        let risk_filter = risk.map(str::trim).filter(|value| !value.is_empty());
        let mut matches = self
            .repository
            .list(filter, scan_pagination)
            .await?
            .items
            .into_iter()
            .filter(|file| {
                let encrypted = file.encrypt_type.as_u8() != 0;
                let failed = file.upload_status.as_str() == "failed";
                let unfinished = file.upload_status.as_str() != "completed";
                let open_multipart = file.is_multipart.unwrap_or(false) && unfinished;

                match risk_filter {
                    Some("encrypted") => encrypted,
                    Some("failed") => failed,
                    Some("unfinished") => unfinished,
                    Some("multipart") => open_multipart,
                    _ => encrypted || failed || unfinished || open_multipart,
                }
            })
            .collect::<Vec<_>>();
        let total = matches.len() as i64;
        let offset = pagination.offset() as usize;
        let items = if offset < matches.len() {
            matches
                .drain(offset..)
                .take(pagination.page_size as usize)
                .collect()
        } else {
            Vec::new()
        };

        Ok(PagedResult::new(items, total, &pagination))
    }

    /// 在未启用数据库时拒绝后台安全风险查询，避免返回伪造空列表。
    #[cfg(not(feature = "database"))]
    pub async fn list_admin_file_security(
        &self,
        _tenant_id: Option<Uuid>,
        _risk: Option<&str>,
        _page: u32,
        _page_size: u32,
    ) -> Result<PagedResult<repo_entities::FileEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "list_admin_file_security requires database feature".to_string(),
        ))
    }

    /// 删除文件
    #[cfg(feature = "database")]
    pub async fn delete_file(&self, user_id: i64, file_id: &str) -> Result<(), AppError> {
        let file = self
            .repository
            .find_by_file_id(file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, file_id))?;

        // 从存储删除
        self.storage
            .delete(&file.bucket, file_id)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 软删除数据库记录
        self.repository
            .soft_delete(file.id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

        self.media_hook.on_file_deleted(user_id, file_id);
        Ok(())
    }

    /// 删除文件。
    #[cfg(not(feature = "database"))]
    pub async fn delete_file(&self, _user_id: i64, _file_id: &str) -> Result<(), AppError> {
        Err(AppError::with_message(
            ErrorCode::General,
            "delete_file requires database feature",
        ))
    }

    // ========================================================================
    // 分片上传
    // ========================================================================

    /// 初始化分片上传
    pub async fn init_multipart(
        &self,
        uploader_id: i64,
        tenant_id: Uuid,
        req: InitMultipartRequest,
    ) -> Result<InitMultipartResponse, AppError> {
        // 验证上传
        let mime_type = crate::storage::utils::guess_mime_type(&req.filename);
        self.validate_upload(req.size as u64, mime_type.as_deref())?;

        // 推断内容类型
        let content_type = mime_type
            .as_ref()
            .map(|m| FileContentType::from_mime(m))
            .unwrap_or(FileContentType::Unknown);

        self.validate_client_file_id(
            &req.bucket,
            &req.client_file_id,
            req.encrypt_type,
            content_type,
        )?;
        let file_id = req.client_file_id.trim().to_string();

        // 计算分片数
        let part_size = self.config.upload.part_size;
        let total_parts = (req.size as u64).div_ceil(part_size) as i32;

        // 初始化存储分片上传
        let upload_id = self
            .storage
            .init_multipart(&req.bucket, &file_id, mime_type.as_deref())
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 保存到数据库
        #[cfg(feature = "database")]
        {
            let requested_media_metadata = req.media_metadata.clone();
            let media_relation = Self::merge_media_relation(&file_id, req.media_relation.clone())?;
            self.validate_media_relation(tenant_id, content_type, &media_relation)
                .await?;
            let media_metadata_json = Self::media_metadata_json(&requested_media_metadata)?;
            let relation_fields =
                Self::media_relation_entity_from_dto(&media_relation, media_metadata_json);
            let (media_role, variant_type, variant_param_hash, source_uuid) =
                Self::relation_identity(&media_relation);
            let new_file = repo_entities::NewFileEntity {
                id: Uuid::new_v4(),
                tenant_id,
                uploader_id,
                file_id: file_id.clone(),
                original_name: req.filename.clone(),
                file_size: req.size,
                md5_hash: req.md5.clone().unwrap_or_default(),
                mime_type: mime_type.clone(),
                encrypt_type: repo_entities::AttachmentEncryptType::from_u8(
                    req.encrypt_type.as_u8(),
                ),
                content_type: repo_entities::FileContentType::from_u8(content_type.as_u8()),
                storage_mode: repo_entities::StorageMode::Local,
                bucket: req.bucket.clone(),
                storage_path: String::new(),
                is_multipart: Some(true),
                multipart_upload_id: Some(upload_id.clone()),
                total_parts: Some(total_parts),
                uploaded_parts: Some(0),
                upload_status: repo_entities::UploadStatus::Uploading,
                encryption_key: req.encryption_key.clone(), // 保存加密密钥
                media_role,
                relation_flags: relation_fields.relation_flags,
                variant_type,
                variant_param_hash,
                source_uuid,
                source_file_id: relation_fields.source_file_id,
                cover_file_id: relation_fields.cover_file_id,
                cover_params_json: relation_fields.cover_params_json,
                media_metadata_json: relation_fields.media_metadata_json,
                processing_status: relation_fields.processing_status,
                processing_error_json: relation_fields.processing_error_json,
            };

            self.repository
                .create(new_file)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;
        }

        Ok(InitMultipartResponse {
            file_id,
            upload_id,
            part_size,
            total_parts,
        })
    }

    /// 上传分片
    pub async fn upload_part(
        &self,
        req: UploadPartRequest,
        data: Vec<u8>,
    ) -> Result<PartInfoDto, AppError> {
        // 获取文件信息以确定桶
        #[cfg(feature = "database")]
        let file = self
            .repository
            .find_by_file_id(&req.file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, &req.file_id))?;

        #[cfg(feature = "database")]
        let bucket = &file.bucket;

        #[cfg(not(feature = "database"))]
        let bucket = "default";

        // 上传分片
        let part_info = self
            .storage
            .upload_part(bucket, &req.file_id, &req.upload_id, req.part_number, data)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 更新数据库中的已上传分片数
        #[cfg(feature = "database")]
        {
            let new_count = file.uploaded_parts.unwrap_or(0) + 1;
            self.repository
                .update_uploaded_parts(file.id, new_count)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;
        }

        Ok(PartInfoDto {
            part_number: part_info.part_number,
            etag: part_info.etag,
            size: Some(part_info.size as i64),
        })
    }

    /// 完成分片上传
    pub async fn complete_multipart(
        &self,
        req: CompleteMultipartRequest,
    ) -> Result<UploadResponse, AppError> {
        // 获取文件信息
        #[cfg(feature = "database")]
        let file = self
            .repository
            .find_by_file_id(&req.file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, &req.file_id))?;

        #[cfg(feature = "database")]
        let bucket = &file.bucket;

        #[cfg(not(feature = "database"))]
        let bucket = "default";

        // 转换分片信息
        let parts: Vec<StoragePartInfo> = req
            .parts
            .iter()
            .map(|p| StoragePartInfo {
                part_number: p.part_number,
                etag: p.etag.clone(),
                size: 0, // 完成时不需要 size
            })
            .collect();

        // 完成存储上传
        let result = self
            .storage
            .complete_multipart(bucket, &req.file_id, &req.upload_id, parts)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 更新数据库
        #[cfg(feature = "database")]
        {
            let update = repo_entities::UpdateFileEntity {
                storage_path: Some(result.path.clone()),
                uploaded_parts: None,
                upload_status: Some(repo_entities::UploadStatus::Completed),
                completed_at: Some(Utc::now()),
                deleted_at: None,
                ..Default::default()
            };

            self.repository
                .update(file.id, update)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

            let media_relation = FileMediaRelationDto {
                media_role: file.media_role.as_deref().and_then(|value| match value {
                    "original" => Some(FileMediaRole::Original),
                    "cover" => Some(FileMediaRole::Cover),
                    "thumbnail" => Some(FileMediaRole::Thumbnail),
                    "preview" => Some(FileMediaRole::Preview),
                    _ => None,
                }),
                relation_flags: file.relation_flags.map(|value| value as u32),
                variant_type: file.variant_type.as_deref().and_then(|value| match value {
                    "original" => Some(FileVariantType::Original),
                    "video_cover" => Some(FileVariantType::VideoCover),
                    "image_crop" => Some(FileVariantType::ImageCrop),
                    "image_compress" => Some(FileVariantType::ImageCompress),
                    "webm_first_frame_png" => Some(FileVariantType::WebmFirstFramePng),
                    "webm_frame_sequence" => Some(FileVariantType::WebmFrameSequence),
                    _ => None,
                }),
                variant_param_hash: file.variant_param_hash.map(|value| value as u64),
                source_uuid: file.source_uuid.clone(),
                source_file_id: file.source_file_id.clone(),
                cover_file_id: file.cover_file_id.clone(),
                cover_params_json: file.cover_params_json.clone(),
            };
            self.mark_linked_cover_completed(
                file.tenant_id,
                &req.file_id,
                FileContentType::from_u8(file.content_type.as_u8()),
                &media_relation,
            )
            .await?;
        }

        #[cfg(feature = "database")]
        let size = file.file_size;
        #[cfg(not(feature = "database"))]
        let size = result.size as i64;

        Ok(UploadResponse {
            file_id: req.file_id.clone(),
            md5: result.md5,
            storage_path: result.path,
            file_size: size,
            download_url: format!("/api/fs/download/{}", req.file_id),
        })
    }

    /// 取消分片上传
    pub async fn abort_multipart(&self, file_id: &str, upload_id: &str) -> Result<(), AppError> {
        // 获取文件信息
        #[cfg(feature = "database")]
        let file = self
            .repository
            .find_by_file_id(file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, file_id))?;

        #[cfg(feature = "database")]
        let bucket = &file.bucket;

        #[cfg(not(feature = "database"))]
        let bucket = "default";

        // 取消存储上传
        self.storage
            .abort_multipart(bucket, file_id, upload_id)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 更新数据库状态
        #[cfg(feature = "database")]
        {
            let update = repo_entities::UpdateFileEntity {
                storage_path: None,
                uploaded_parts: None,
                upload_status: Some(repo_entities::UploadStatus::Failed),
                completed_at: None,
                deleted_at: Some(Utc::now()),
                ..Default::default()
            };

            self.repository
                .update(file.id, update)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;
        }

        Ok(())
    }

    // ========================================================================
    // Direct S3 预签名 URL 方法
    // ========================================================================

    /// 检查是否为 direct_s3 模式
    pub fn is_direct_s3_mode(&self) -> bool {
        matches!(self.config.storage_mode, StorageModeConfig::DirectS3)
    }

    /// 获取桶策略
    fn get_bucket_policy(&self, bucket: &str) -> Result<BucketPolicy, AppError> {
        self.config
            .get_bucket(bucket)
            .map(|b| b.policy.clone())
            .ok_or_else(|| {
                AppError::with_message(
                    ErrorCode::FileNotFound,
                    format!("Bucket not found: {}", bucket),
                )
            })
    }

    /// 获取上传预签名 URL
    ///
    /// 客户端在 direct_s3 模式下，调用此接口获取预签名 URL，然后直接上传到 S3
    pub async fn get_presigned_upload_url(
        &self,
        uploader_id: i64,
        tenant_id: Uuid,
        req: PresignedUploadRequest,
    ) -> Result<PresignedUploadResponse, AppError> {
        // 验证是否为 direct_s3 模式
        if !self.is_direct_s3_mode() {
            return Err(AppError::with_message(
                ErrorCode::ServiceUnavailable,
                "Presigned URLs are only available in direct_s3 mode",
            ));
        }

        // 推断 MIME 类型
        let mime_type = crate::storage::utils::guess_mime_type(&req.filename);

        // 验证上传
        self.validate_upload(req.size as u64, mime_type.as_deref())?;

        // 推断内容类型
        let content_type = mime_type
            .as_ref()
            .map(|m| FileContentType::from_mime(m))
            .unwrap_or(FileContentType::Unknown);

        self.validate_client_file_id(
            &req.bucket,
            &req.client_file_id,
            req.encrypt_type,
            content_type,
        )?;
        let file_id = req.client_file_id.trim().to_string();

        // 获取预签名URL
        let expires_in = req.expires_in.unwrap_or(3600);
        let presigned = self
            .storage
            .generate_presigned_upload_url(&req.bucket, &file_id, expires_in)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 保存到数据库 (状态为 Pending)
        #[cfg(feature = "database")]
        {
            let requested_media_metadata = req.media_metadata.clone();
            let media_relation = Self::merge_media_relation(&file_id, req.media_relation.clone())?;
            self.validate_media_relation(tenant_id, content_type, &media_relation)
                .await?;
            let media_metadata_json = Self::media_metadata_json(&requested_media_metadata)?;
            let relation_fields =
                Self::media_relation_entity_from_dto(&media_relation, media_metadata_json);
            let (media_role, variant_type, variant_param_hash, source_uuid) =
                Self::relation_identity(&media_relation);
            let new_file = repo_entities::NewFileEntity {
                id: Uuid::new_v4(),
                tenant_id,
                uploader_id,
                file_id: file_id.clone(),
                original_name: req.filename.clone(),
                file_size: req.size,
                md5_hash: req.md5.clone().unwrap_or_default(),
                mime_type: mime_type.clone(),
                encrypt_type: repo_entities::AttachmentEncryptType::from_u8(
                    req.encrypt_type.as_u8(),
                ),
                content_type: repo_entities::FileContentType::from_u8(content_type.as_u8()),
                storage_mode: repo_entities::StorageMode::DirectS3,
                bucket: req.bucket.clone(),
                storage_path: format!("{}/{}", req.bucket, file_id),
                is_multipart: Some(false),
                multipart_upload_id: None,
                total_parts: None,
                uploaded_parts: None,
                upload_status: repo_entities::UploadStatus::Pending,
                encryption_key: req.encryption_key.clone(),
                media_role,
                relation_flags: relation_fields.relation_flags,
                variant_type,
                variant_param_hash,
                source_uuid,
                source_file_id: relation_fields.source_file_id,
                cover_file_id: relation_fields.cover_file_id,
                cover_params_json: relation_fields.cover_params_json,
                media_metadata_json: relation_fields.media_metadata_json,
                processing_status: relation_fields.processing_status,
                processing_error_json: relation_fields.processing_error_json,
            };

            self.repository
                .create(new_file)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;
        }

        Ok(PresignedUploadResponse {
            file_id,
            upload_url: presigned.url,
            expires_at: presigned.expires_at,
            method: presigned.method,
        })
    }

    /// 获取下载预签名 URL
    ///
    /// 对于 private 桶，返回预签名 URL
    /// 对于 public 桶，返回直接访问 URL
    pub async fn get_presigned_download_url(
        &self,
        req: PresignedDownloadRequest,
    ) -> Result<PresignedDownloadResponse, AppError> {
        // 验证是否为 direct_s3 模式
        if !self.is_direct_s3_mode() {
            return Err(AppError::with_message(
                ErrorCode::ServiceUnavailable,
                "Presigned URLs are only available in direct_s3 mode",
            ));
        }

        let bucket_policy = self.get_bucket_policy(&req.bucket)?;
        let expires_in = req.expires_in.unwrap_or(3600);

        // 检查文件是否存在
        if !self
            .storage
            .exists(&req.bucket, &req.file_id)
            .await
            .map_err(|e| self.map_storage_error(e))?
        {
            return Err(AppError::with_message(
                ErrorCode::FileNotFound,
                &req.file_id,
            ));
        }

        // direct_s3 下统一返回预签名下载 URL，避免桶策略/ACL 差异导致 403。
        // 注意：bucket_policy 仍被保留用于配置合法性校验。
        let _ = bucket_policy;
        let presigned = self
            .storage
            .generate_presigned_download_url(&req.bucket, &req.file_id, expires_in)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        Ok(PresignedDownloadResponse {
            file_id: req.file_id,
            download_url: presigned.url,
            expires_at: presigned.expires_at,
            method: presigned.method,
            direct_url: None,
        })
    }

    /// 初始化分片上传并获取所有分片的预签名 URL
    pub async fn init_presigned_multipart(
        &self,
        uploader_id: i64,
        tenant_id: Uuid,
        req: PresignedMultipartInitRequest,
    ) -> Result<PresignedMultipartInitResponse, AppError> {
        // 验证是否为 direct_s3 模式
        if !self.is_direct_s3_mode() {
            return Err(AppError::with_message(
                ErrorCode::ServiceUnavailable,
                "Presigned URLs are only available in direct_s3 mode",
            ));
        }

        // 推断 MIME 类型
        let mime_type = crate::storage::utils::guess_mime_type(&req.filename);

        // 验证上传
        self.validate_upload(req.size as u64, mime_type.as_deref())?;

        // 推断内容类型
        let content_type = mime_type
            .as_ref()
            .map(|m| FileContentType::from_mime(m))
            .unwrap_or(FileContentType::Unknown);

        self.validate_client_file_id(
            &req.bucket,
            &req.client_file_id,
            req.encrypt_type,
            content_type,
        )?;
        let file_id = req.client_file_id.trim().to_string();

        // 计算分片数
        let part_size = self.config.upload.part_size;
        let total_parts = (req.size as u64).div_ceil(part_size) as i32;

        // 初始化存储分片上传
        let upload_id = self
            .storage
            .init_multipart(&req.bucket, &file_id, mime_type.as_deref())
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 生成所有分片的预签名 URL
        let expires_in = req.expires_in.unwrap_or(3600);
        let mut part_urls = Vec::with_capacity(total_parts as usize);

        for part_number in 1..=total_parts {
            let presigned = self
                .storage
                .generate_presigned_part_url(
                    &req.bucket,
                    &file_id,
                    &upload_id,
                    part_number,
                    expires_in,
                )
                .await
                .map_err(|e| self.map_storage_error(e))?;

            part_urls.push(PresignedPartUrl {
                part_number,
                upload_url: presigned.url,
                expires_at: presigned.expires_at,
            });
        }

        // 保存到数据库
        #[cfg(feature = "database")]
        {
            let requested_media_metadata = req.media_metadata.clone();
            let media_relation = Self::merge_media_relation(&file_id, req.media_relation.clone())?;
            self.validate_media_relation(tenant_id, content_type, &media_relation)
                .await?;
            let media_metadata_json = Self::media_metadata_json(&requested_media_metadata)?;
            let relation_fields =
                Self::media_relation_entity_from_dto(&media_relation, media_metadata_json);
            let (media_role, variant_type, variant_param_hash, source_uuid) =
                Self::relation_identity(&media_relation);
            let new_file = repo_entities::NewFileEntity {
                id: Uuid::new_v4(),
                tenant_id,
                uploader_id,
                file_id: file_id.clone(),
                original_name: req.filename.clone(),
                file_size: req.size,
                md5_hash: req.md5.clone().unwrap_or_default(),
                mime_type: mime_type.clone(),
                encrypt_type: repo_entities::AttachmentEncryptType::from_u8(
                    req.encrypt_type.as_u8(),
                ),
                content_type: repo_entities::FileContentType::from_u8(content_type.as_u8()),
                storage_mode: repo_entities::StorageMode::DirectS3,
                bucket: req.bucket.clone(),
                storage_path: String::new(),
                is_multipart: Some(true),
                multipart_upload_id: Some(upload_id.clone()),
                total_parts: Some(total_parts),
                uploaded_parts: Some(0),
                upload_status: repo_entities::UploadStatus::Uploading,
                encryption_key: req.encryption_key.clone(),
                media_role,
                relation_flags: relation_fields.relation_flags,
                variant_type,
                variant_param_hash,
                source_uuid,
                source_file_id: relation_fields.source_file_id,
                cover_file_id: relation_fields.cover_file_id,
                cover_params_json: relation_fields.cover_params_json,
                media_metadata_json: relation_fields.media_metadata_json,
                processing_status: relation_fields.processing_status,
                processing_error_json: relation_fields.processing_error_json,
            };

            self.repository
                .create(new_file)
                .await
                .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;
        }

        Ok(PresignedMultipartInitResponse {
            file_id,
            upload_id,
            part_size,
            total_parts,
            part_urls,
        })
    }

    /// 刷新已有 direct_s3 分片上传的预签名 URL。
    pub async fn refresh_presigned_multipart_urls(
        &self,
        req: PresignedMultipartRefreshRequest,
    ) -> Result<PresignedMultipartRefreshResponse, AppError> {
        if !self.is_direct_s3_mode() {
            return Err(AppError::with_message(
                ErrorCode::ServiceUnavailable,
                "Presigned URLs are only available in direct_s3 mode",
            ));
        }
        if req.file_id.trim().is_empty() {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "file_id is required",
            ));
        }
        if req.upload_id.trim().is_empty() {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "upload_id is required",
            ));
        }

        let expires_in = req.expires_in.unwrap_or(3600);
        let part_numbers = if req.part_numbers.is_empty() {
            #[cfg(feature = "database")]
            {
                match self.repository.find_by_file_id(&req.file_id).await {
                    Ok(Some(file)) => {
                        let total_parts = file.total_parts.unwrap_or_default().max(0);
                        (1..=total_parts).collect::<Vec<_>>()
                    }
                    Ok(None) => {
                        return Err(AppError::with_message(
                            ErrorCode::FileNotFound,
                            "file record not found for multipart upload",
                        ));
                    }
                    Err(e) => {
                        return Err(AppError::with_message(ErrorCode::General, e.to_string()));
                    }
                }
            }
            #[cfg(not(feature = "database"))]
            {
                return Err(AppError::with_message(
                    ErrorCode::InvalidParams,
                    "part_numbers is required when database feature is disabled",
                ));
            }
        } else {
            req.part_numbers.clone()
        };

        if part_numbers.iter().any(|part_number| *part_number <= 0) {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "part_numbers must be positive",
            ));
        }

        let mut part_urls = Vec::with_capacity(part_numbers.len());
        for part_number in part_numbers {
            let presigned = self
                .storage
                .generate_presigned_part_url(
                    &req.bucket,
                    &req.file_id,
                    &req.upload_id,
                    part_number,
                    expires_in,
                )
                .await
                .map_err(|e| self.map_storage_error(e))?;

            part_urls.push(PresignedPartUrl {
                part_number,
                upload_url: presigned.url,
                expires_at: presigned.expires_at,
            });
        }

        Ok(PresignedMultipartRefreshResponse {
            file_id: req.file_id,
            upload_id: req.upload_id,
            part_urls,
        })
    }

    /// 确认单文件上传完成 (direct_s3 模式)
    ///
    /// 客户端直接上传到 S3 后，调用此接口确认上传完成
    #[cfg(feature = "database")]
    pub async fn confirm_upload(
        &self,
        req: ConfirmUploadRequest,
    ) -> Result<UploadResponse, AppError> {
        // 获取文件信息
        let file = self
            .repository
            .find_by_file_id(&req.file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, &req.file_id))?;

        // 验证文件确实已上传到 S3
        let exists = self
            .storage
            .exists(&req.bucket, &req.file_id)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        if !exists {
            return Err(AppError::with_message(
                ErrorCode::FileNotFound,
                "File not found in storage, upload may have failed",
            ));
        }

        // 更新数据库状态
        let media_relation = Self::merge_media_relation(&req.file_id, req.media_relation.clone())?;
        let requested_media_metadata = req.media_metadata.clone();
        let media_metadata_json = Self::media_metadata_json(&requested_media_metadata)?;
        let relation_fields =
            Self::media_relation_entity_from_dto(&media_relation, media_metadata_json);
        let update = repo_entities::UpdateFileEntity {
            storage_path: Some(format!("{}/{}", req.bucket, req.file_id)),
            uploaded_parts: None,
            upload_status: Some(repo_entities::UploadStatus::Completed),
            completed_at: Some(Utc::now()),
            deleted_at: None,
            media_role: media_relation
                .media_role
                .map(|value| value.as_str().to_string()),
            relation_flags: relation_fields.relation_flags,
            variant_type: media_relation
                .variant_type
                .map(|value| value.as_str().to_string()),
            variant_param_hash: media_relation.variant_param_hash.map(|value| value as i64),
            source_uuid: media_relation.source_uuid.clone(),
            source_file_id: relation_fields.source_file_id,
            cover_file_id: relation_fields.cover_file_id,
            cover_params_json: relation_fields.cover_params_json,
            media_metadata_json: relation_fields.media_metadata_json,
            processing_status: relation_fields.processing_status,
            processing_error_json: relation_fields.processing_error_json,
        };

        self.repository
            .update(file.id, update)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

        self.mark_linked_cover_completed(
            file.tenant_id,
            &req.file_id,
            FileContentType::from_u8(file.content_type.as_u8()),
            &media_relation,
        )
        .await?;

        Ok(UploadResponse {
            file_id: req.file_id.clone(),
            md5: file.md5_hash,
            storage_path: format!("{}/{}", req.bucket, req.file_id),
            file_size: file.file_size,
            download_url: format!("/api/fs/download/{}", req.file_id),
        })
    }

    /// 确认单文件上传完成 (direct_s3 模式)。
    #[cfg(not(feature = "database"))]
    pub async fn confirm_upload(
        &self,
        _req: ConfirmUploadRequest,
    ) -> Result<UploadResponse, AppError> {
        Err(AppError::with_message(
            ErrorCode::General,
            "confirm_upload requires database feature",
        ))
    }

    /// 确认分片上传完成 (direct_s3 模式)
    ///
    /// 客户端直接上传所有分片到 S3 后，调用此接口完成分片上传
    #[cfg(feature = "database")]
    pub async fn confirm_multipart(
        &self,
        req: ConfirmMultipartRequest,
    ) -> Result<UploadResponse, AppError> {
        // 获取文件信息
        let file = self
            .repository
            .find_by_file_id(&req.file_id)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?
            .ok_or_else(|| AppError::with_message(ErrorCode::FileNotFound, &req.file_id))?;

        // 转换分片信息
        let parts: Vec<StoragePartInfo> = req
            .parts
            .iter()
            .map(|p| StoragePartInfo {
                part_number: p.part_number,
                etag: p.etag.clone(),
                size: p.size.unwrap_or(0) as u64,
            })
            .collect();

        // 调用存储后端完成分片上传
        let result = self
            .storage
            .complete_multipart(&req.bucket, &req.file_id, &req.upload_id, parts)
            .await
            .map_err(|e| self.map_storage_error(e))?;

        // 更新数据库
        let media_relation = Self::merge_media_relation(&req.file_id, req.media_relation.clone())?;
        let requested_media_metadata = req.media_metadata.clone();
        let media_metadata_json = Self::media_metadata_json(&requested_media_metadata)?;
        let relation_fields =
            Self::media_relation_entity_from_dto(&media_relation, media_metadata_json);
        let update = repo_entities::UpdateFileEntity {
            storage_path: Some(result.path.clone()),
            uploaded_parts: None,
            upload_status: Some(repo_entities::UploadStatus::Completed),
            completed_at: Some(Utc::now()),
            deleted_at: None,
            media_role: media_relation
                .media_role
                .map(|value| value.as_str().to_string()),
            relation_flags: relation_fields.relation_flags,
            variant_type: media_relation
                .variant_type
                .map(|value| value.as_str().to_string()),
            variant_param_hash: media_relation.variant_param_hash.map(|value| value as i64),
            source_uuid: media_relation.source_uuid.clone(),
            source_file_id: relation_fields.source_file_id,
            cover_file_id: relation_fields.cover_file_id,
            cover_params_json: relation_fields.cover_params_json,
            media_metadata_json: relation_fields.media_metadata_json,
            processing_status: relation_fields.processing_status,
            processing_error_json: relation_fields.processing_error_json,
        };

        self.repository
            .update(file.id, update)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

        self.mark_linked_cover_completed(
            file.tenant_id,
            &req.file_id,
            FileContentType::from_u8(file.content_type.as_u8()),
            &media_relation,
        )
        .await?;

        Ok(UploadResponse {
            file_id: req.file_id.clone(),
            md5: result.md5,
            storage_path: result.path,
            file_size: file.file_size,
            download_url: format!("/api/fs/download/{}", req.file_id),
        })
    }

    /// 确认分片上传完成 (direct_s3 模式)。
    #[cfg(not(feature = "database"))]
    pub async fn confirm_multipart(
        &self,
        _req: ConfirmMultipartRequest,
    ) -> Result<UploadResponse, AppError> {
        Err(AppError::with_message(
            ErrorCode::General,
            "confirm_multipart requires database feature",
        ))
    }

    // ========================================================================
    // 辅助方法
    // ========================================================================

    /// 获取当前存储模式
    #[allow(dead_code)]
    fn get_storage_mode(&self) -> StorageMode {
        match self.config.storage_mode {
            StorageModeConfig::Local => StorageMode::Local,
            StorageModeConfig::ProxyS3 => StorageMode::ProxyS3,
            StorageModeConfig::DirectS3 => StorageMode::DirectS3,
        }
    }

    /// 将存储错误映射为应用错误
    fn map_storage_error(&self, e: StorageError) -> AppError {
        match e {
            StorageError::NotFound(_) => {
                AppError::with_message(ErrorCode::FileNotFound, e.to_string())
            }
            StorageError::BucketNotFound(_) => {
                AppError::with_message(ErrorCode::FileNotFound, e.to_string())
            }
            StorageError::ValidationError(_) => {
                AppError::with_message(ErrorCode::InvalidParams, e.to_string())
            }
            StorageError::MultipartError(_) => {
                AppError::with_message(ErrorCode::General, e.to_string())
            }
            StorageError::PartReceiptMismatch => AppError::new(ErrorCode::FileUploadIncomplete),
            StorageError::PresignedUrlError(_) => {
                AppError::with_message(ErrorCode::ServiceUnavailable, e.to_string())
            }
            _ => AppError::with_message(ErrorCode::ServiceUnavailable, e.to_string()),
        }
    }
}

// ============================================================================
// API 响应类型
// ============================================================================

/// 文件系统配置响应
#[derive(Debug, Clone, serde::Serialize)]
pub struct FsConfigResponse {
    pub storage_mode: String,
    pub max_file_size: u64,
    pub allowed_mime_types: Vec<String>,
    pub multipart_threshold: u64,
    /// Deployment namespace used when a client generates the file ID.
    pub file_id_namespace: i64,
    pub buckets: Vec<BucketInfo>,
}

/// 桶信息
#[derive(Debug, Clone, serde::Serialize)]
pub struct BucketInfo {
    pub name: String,
    pub policy: String,
}
