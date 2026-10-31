#![cfg(feature = "database")]

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use async_trait::async_trait;
use chrono::Utc;
use mp_server::{
    config::{BucketConfig, BucketPolicy, FileSystemConfig, LocalStorageConfig, StorageModeConfig},
    models::file::{
        generate_file_id_v5, AttachmentEncryptType, FileContentType, FileMediaMetadataDto,
        FileMediaRelationDto, FileMediaRole, FileVariantType, UploadRequest,
    },
    repository::{
        FileEntity, FileFilter, FileRepository, NewFileEntity, PagedResult, Pagination,
        RepositoryError, UpdateFileEntity,
    },
    services::FileService,
    storage::{
        FileMetadata, PartInfo, PresignedUrl, RangeDownloadResult, StorageBackend, StorageError,
        StorageResult,
    },
};
use tokio::io::{AsyncRead, ReadBuf};
use uuid::Uuid;

#[derive(Default)]
struct ContractFileRepository {
    files: Mutex<HashMap<String, FileEntity>>,
}

#[async_trait]
impl FileRepository for ContractFileRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<FileEntity>, RepositoryError> {
        Ok(self
            .files
            .lock()
            .expect("repository mutex should not be poisoned")
            .values()
            .find(|file| file.id == id)
            .cloned())
    }

    async fn find_by_file_id(&self, file_id: &str) -> Result<Option<FileEntity>, RepositoryError> {
        Ok(self
            .files
            .lock()
            .expect("repository mutex should not be poisoned")
            .get(file_id)
            .cloned())
    }

    async fn find_by_md5(
        &self,
        _tenant_id: Uuid,
        _bucket: &str,
        _md5: &str,
    ) -> Result<Option<FileEntity>, RepositoryError> {
        Ok(None)
    }

    async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError> {
        let now = Utc::now();
        let entity = FileEntity {
            id: file.id,
            tenant_id: file.tenant_id,
            uploader_id: file.uploader_id,
            file_id: file.file_id,
            original_name: file.original_name,
            file_size: file.file_size,
            md5_hash: file.md5_hash,
            mime_type: file.mime_type,
            encrypt_type: file.encrypt_type,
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
            completed_at: Some(now),
            deleted_at: None,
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
        self.files
            .lock()
            .expect("repository mutex should not be poisoned")
            .insert(entity.file_id.clone(), entity.clone());
        Ok(entity)
    }

    async fn update(
        &self,
        id: Uuid,
        update: UpdateFileEntity,
    ) -> Result<FileEntity, RepositoryError> {
        let mut files = self
            .files
            .lock()
            .expect("repository mutex should not be poisoned");
        let file = files
            .values_mut()
            .find(|file| file.id == id)
            .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;
        if let Some(storage_path) = update.storage_path {
            file.storage_path = storage_path;
        }
        if let Some(uploaded_parts) = update.uploaded_parts {
            file.uploaded_parts = Some(uploaded_parts);
        }
        if let Some(upload_status) = update.upload_status {
            file.upload_status = upload_status;
        }
        if let Some(completed_at) = update.completed_at {
            file.completed_at = Some(completed_at);
        }
        if let Some(deleted_at) = update.deleted_at {
            file.deleted_at = Some(deleted_at);
        }
        if let Some(media_role) = update.media_role {
            file.media_role = Some(media_role);
        }
        if let Some(relation_flags) = update.relation_flags {
            file.relation_flags = Some(relation_flags);
        }
        if let Some(variant_type) = update.variant_type {
            file.variant_type = Some(variant_type);
        }
        if let Some(variant_param_hash) = update.variant_param_hash {
            file.variant_param_hash = Some(variant_param_hash);
        }
        if let Some(source_uuid) = update.source_uuid {
            file.source_uuid = Some(source_uuid);
        }
        if let Some(source_file_id) = update.source_file_id {
            file.source_file_id = Some(source_file_id);
        }
        if let Some(cover_file_id) = update.cover_file_id {
            file.cover_file_id = Some(cover_file_id);
        }
        if let Some(cover_params_json) = update.cover_params_json {
            file.cover_params_json = Some(cover_params_json);
        }
        if let Some(media_metadata_json) = update.media_metadata_json {
            file.media_metadata_json = Some(media_metadata_json);
        }
        if let Some(processing_status) = update.processing_status {
            file.processing_status = Some(processing_status);
        }
        if let Some(processing_error_json) = update.processing_error_json {
            file.processing_error_json = Some(processing_error_json);
        }
        Ok(file.clone())
    }

    async fn update_uploaded_parts(&self, id: Uuid, count: i32) -> Result<(), RepositoryError> {
        let mut files = self
            .files
            .lock()
            .expect("repository mutex should not be poisoned");
        let file = files
            .values_mut()
            .find(|file| file.id == id)
            .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;
        file.uploaded_parts = Some(count);
        Ok(())
    }

    async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError> {
        let mut files = self
            .files
            .lock()
            .expect("repository mutex should not be poisoned");
        let file = files
            .values_mut()
            .find(|file| file.id == id)
            .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;
        file.deleted_at = Some(Utc::now());
        Ok(())
    }

    async fn list(
        &self,
        filter: FileFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        let mut items: Vec<FileEntity> = self
            .files
            .lock()
            .expect("repository mutex should not be poisoned")
            .values()
            .filter(|file| {
                file.deleted_at.is_none()
                    && filter
                        .tenant_id
                        .is_none_or(|tenant_id| file.tenant_id == tenant_id)
                    && filter
                        .uploader_id
                        .is_none_or(|uploader_id| file.uploader_id == uploader_id)
                    && filter
                        .bucket
                        .as_ref()
                        .is_none_or(|bucket| file.bucket == *bucket)
                    && filter
                        .upload_status
                        .as_ref()
                        .is_none_or(|status| file.upload_status.as_str() == status.as_str())
            })
            .cloned()
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
        let total = items.len() as i64;
        let offset = pagination.offset() as usize;
        let page_items = items
            .into_iter()
            .skip(offset)
            .take(pagination.page_size as usize)
            .collect();
        Ok(PagedResult::new(page_items, total, &pagination))
    }

    async fn list_by_uploader(
        &self,
        _uploader_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        Ok(PagedResult::new(Vec::new(), 0, &pagination))
    }
}

#[derive(Default)]
struct MemoryStorage {
    objects: Mutex<HashMap<(String, String), Vec<u8>>>,
    multipart: Mutex<HashSet<(String, String, String)>>,
}

#[async_trait]
impl StorageBackend for MemoryStorage {
    async fn init(&self) -> Result<(), StorageError> {
        Ok(())
    }

    async fn upload(
        &self,
        bucket: &str,
        file_id: &str,
        data: Vec<u8>,
        _content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        let md5 = format!("{:x}", md5::compute(&data));
        let size = data.len() as u64;
        self.objects
            .lock()
            .expect("storage mutex should not be poisoned")
            .insert((bucket.to_string(), file_id.to_string()), data);
        Ok(StorageResult {
            path: format!("{bucket}/{file_id}"),
            size,
            md5: md5.clone(),
            etag: Some(md5),
        })
    }

    async fn upload_stream(
        &self,
        _bucket: &str,
        _file_id: &str,
        _reader: Box<dyn AsyncRead + Send + Unpin>,
        _size: u64,
        _content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        Err(StorageError::Other("stream upload is not used".to_string()))
    }

    async fn download(&self, bucket: &str, file_id: &str) -> Result<Vec<u8>, StorageError> {
        self.objects
            .lock()
            .expect("storage mutex should not be poisoned")
            .get(&(bucket.to_string(), file_id.to_string()))
            .cloned()
            .ok_or_else(|| StorageError::NotFound(file_id.to_string()))
    }

    async fn download_stream(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, StorageError> {
        let data = self.download(bucket, file_id).await?;
        Ok(Box::new(CursorReader::new(data)))
    }

    async fn download_range(
        &self,
        bucket: &str,
        file_id: &str,
        start: u64,
        end: Option<u64>,
    ) -> Result<RangeDownloadResult, StorageError> {
        let data = self.download(bucket, file_id).await?;
        let total_size = data.len() as u64;
        let end = end
            .unwrap_or(total_size.saturating_sub(1))
            .min(total_size.saturating_sub(1));
        let slice = if start <= end && start < total_size {
            data[start as usize..=end as usize].to_vec()
        } else {
            Vec::new()
        };
        Ok(RangeDownloadResult {
            stream: Box::new(CursorReader::new(slice)),
            content_length: end.saturating_sub(start).saturating_add(1),
            start,
            end,
            total_size,
        })
    }

    async fn delete(&self, bucket: &str, file_id: &str) -> Result<(), StorageError> {
        self.objects
            .lock()
            .expect("storage mutex should not be poisoned")
            .remove(&(bucket.to_string(), file_id.to_string()));
        Ok(())
    }

    async fn exists(&self, bucket: &str, file_id: &str) -> Result<bool, StorageError> {
        Ok(self
            .objects
            .lock()
            .expect("storage mutex should not be poisoned")
            .contains_key(&(bucket.to_string(), file_id.to_string())))
    }

    async fn get_size(&self, bucket: &str, file_id: &str) -> Result<u64, StorageError> {
        Ok(self.download(bucket, file_id).await?.len() as u64)
    }

    async fn get_metadata(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<FileMetadata, StorageError> {
        Ok(FileMetadata {
            size: self.get_size(bucket, file_id).await?,
            content_type: None,
            last_modified: None,
            etag: None,
            custom: HashMap::new(),
        })
    }

    async fn init_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        _content_type: Option<&str>,
    ) -> Result<String, StorageError> {
        let upload_id = "test-upload".to_string();
        self.multipart
            .lock()
            .expect("multipart mutex should not be poisoned")
            .insert((bucket.to_string(), file_id.to_string(), upload_id.clone()));
        Ok(upload_id)
    }

    async fn upload_part(
        &self,
        _bucket: &str,
        _file_id: &str,
        _upload_id: &str,
        part_number: i32,
        data: Vec<u8>,
    ) -> Result<PartInfo, StorageError> {
        Ok(PartInfo {
            part_number,
            etag: format!("{:x}", md5::compute(&data)),
            size: data.len() as u64,
        })
    }

    async fn complete_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        _parts: Vec<PartInfo>,
    ) -> Result<StorageResult, StorageError> {
        self.multipart
            .lock()
            .expect("multipart mutex should not be poisoned")
            .remove(&(
                bucket.to_string(),
                file_id.to_string(),
                upload_id.to_string(),
            ));
        self.upload(bucket, file_id, Vec::new(), None).await
    }

    async fn abort_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<(), StorageError> {
        self.multipart
            .lock()
            .expect("multipart mutex should not be poisoned")
            .remove(&(
                bucket.to_string(),
                file_id.to_string(),
                upload_id.to_string(),
            ));
        Ok(())
    }

    async fn list_parts(
        &self,
        _bucket: &str,
        _file_id: &str,
        _upload_id: &str,
    ) -> Result<Vec<PartInfo>, StorageError> {
        Ok(Vec::new())
    }

    async fn generate_presigned_upload_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        Ok(PresignedUrl {
            url: format!("memory://{bucket}/{file_id}?expires_in={expires_in}"),
            expires_at: chrono::Utc::now().timestamp() + expires_in as i64,
            method: "PUT".to_string(),
        })
    }
}

struct CursorReader {
    cursor: std::io::Cursor<Vec<u8>>,
}

impl CursorReader {
    fn new(data: Vec<u8>) -> Self {
        Self {
            cursor: std::io::Cursor::new(data),
        }
    }
}

impl AsyncRead for CursorReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let remaining = buf.remaining();
        let mut tmp = vec![0; remaining];
        let read = std::io::Read::read(&mut self.cursor, &mut tmp)?;
        buf.put_slice(&tmp[..read]);
        Poll::Ready(Ok(()))
    }
}

fn test_filesystem_config() -> FileSystemConfig {
    FileSystemConfig {
        storage_mode: StorageModeConfig::Local,
        local: LocalStorageConfig {
            base_path: "/tmp/mp-file-media-contract".to_string(),
            buckets: vec![BucketConfig {
                name: "videos".to_string(),
                policy: BucketPolicy::Private,
            }],
        },
        ..FileSystemConfig::default()
    }
}

fn direct_s3_test_filesystem_config() -> FileSystemConfig {
    FileSystemConfig {
        storage_mode: StorageModeConfig::DirectS3,
        local: LocalStorageConfig {
            base_path: "/tmp/mp-file-media-contract-direct-s3".to_string(),
            buckets: vec![BucketConfig {
                name: "videos".to_string(),
                policy: BucketPolicy::Private,
            }],
        },
        ..FileSystemConfig::default()
    }
}

/// Tenant owning the test files (files are tenant-scoped since f2 task 6.15).
fn tenant() -> Uuid {
    Uuid::from_u128(42)
}

/// Value of the app slot in file ids this deployment issues.
fn id_namespace() -> i64 {
    mp_server::config::get_default_app_id()
}

fn new_test_file(file_id: &str, tenant_id: Uuid, source_uuid: Uuid) -> NewFileEntity {
    NewFileEntity {
        id: Uuid::new_v4(),
        tenant_id,
        uploader_id: 1001,
        file_id: file_id.to_string(),
        original_name: format!("{file_id}.bin"),
        file_size: 10,
        md5_hash: format!("{:x}", md5::compute(file_id.as_bytes())),
        mime_type: None,
        encrypt_type: mp_server::repository::AttachmentEncryptType::None,
        content_type: mp_server::repository::FileContentType::Video,
        storage_mode: mp_server::repository::StorageMode::Local,
        bucket: "videos".to_string(),
        storage_path: format!("videos/{file_id}"),
        is_multipart: None,
        multipart_upload_id: None,
        total_parts: None,
        uploaded_parts: None,
        upload_status: mp_server::repository::UploadStatus::Completed,
        encryption_key: None,
        media_role: Some("original".to_string()),
        relation_flags: Some(1),
        variant_type: Some("original".to_string()),
        variant_param_hash: Some(0),
        source_uuid: Some(source_uuid.to_string()),
        source_file_id: None,
        cover_file_id: None,
        cover_params_json: None,
        media_metadata_json: None,
        processing_status: Some("completed".to_string()),
        processing_error_json: None,
    }
}

#[tokio::test]
async fn repository_can_list_source_files_and_link_video_cover() {
    let repository = ContractFileRepository::default();
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000002").unwrap();

    let mut cover = new_test_file("cover-file-id", tenant(), source_uuid);
    cover.content_type = mp_server::repository::FileContentType::Image;
    cover.media_role = Some("cover".to_string());
    cover.variant_type = Some("video_cover".to_string());
    cover.source_file_id = Some("video-file-id".to_string());
    repository
        .create(cover)
        .await
        .expect("cover should be created");

    let video = new_test_file("video-file-id", tenant(), source_uuid);
    repository
        .create(video)
        .await
        .expect("video should be created");

    let source_files = repository
        .list_by_source_uuid(tenant(), &source_uuid.to_string())
        .await
        .expect("source uuid query should work");
    assert_eq!(source_files.len(), 2);

    let inferred_cover = repository
        .find_cover_for_video(tenant(), "video-file-id")
        .await
        .expect("cover lookup should work")
        .expect("same source uuid cover should be found");
    assert_eq!(inferred_cover.file_id, "cover-file-id");

    let linked_video = repository
        .update_media_relation(
            "video-file-id",
            mp_server::repository::FileMediaRelationEntity {
                relation_flags: Some(1),
                source_file_id: None,
                cover_file_id: Some("cover-file-id".to_string()),
                cover_params_json: Some(r#"{"quality":82}"#.to_string()),
                media_metadata_json: Some(r#"{"duration_ms":1000}"#.to_string()),
                processing_status: Some("completed".to_string()),
                processing_error_json: None,
            },
        )
        .await
        .expect("media relation update should work");
    assert_eq!(linked_video.cover_file_id.as_deref(), Some("cover-file-id"));

    let linked_cover = repository
        .find_cover_for_video(tenant(), "video-file-id")
        .await
        .expect("linked cover lookup should work")
        .expect("linked cover should be found");
    assert_eq!(linked_cover.file_id, "cover-file-id");
}

#[tokio::test]
async fn file_service_accepts_v5_media_client_file_id_for_upload() {
    let storage: Arc<dyn StorageBackend> = Arc::new(MemoryStorage::default());
    let repository = Arc::new(ContractFileRepository::default());
    let service = FileService::new(storage, test_filesystem_config(), repository.clone(), None);
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000001").unwrap();
    let client_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::AesGcm,
        FileContentType::Video,
        "videos",
        FileMediaRole::Original,
        0,
        FileVariantType::Original,
        0,
        source_uuid,
    );

    let response = service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "videos".to_string(),
                filename: "clip.mp4".to_string(),
                client_file_id: client_file_id.clone(),
                encrypt_type: AttachmentEncryptType::AesGcm,
                content_type: Some(FileContentType::Video),
                md5: None,
                encryption_key: Some("wrapped-key".to_string()),
                media_metadata: None,
                media_relation: None,
            },
            b"video-bytes".to_vec(),
        )
        .await
        .expect("v5 media upload should pass service validation");

    assert_eq!(response.file_id, client_file_id);
    let stored = repository
        .find_by_file_id(&client_file_id)
        .await
        .expect("repository lookup should work")
        .expect("file entity should be stored");
    assert_eq!(stored.tenant_id, tenant());
    assert_eq!(stored.bucket, "videos");
    assert_eq!(
        stored.content_type,
        mp_server::repository::FileContentType::Video
    );
    assert_eq!(stored.media_role.as_deref(), Some("original"));
    assert_eq!(stored.variant_type.as_deref(), Some("original"));
    assert_eq!(stored.relation_flags, Some(0));
    let expected_source_uuid = source_uuid.to_string();
    assert_eq!(
        stored.source_uuid.as_deref(),
        Some(expected_source_uuid.as_str())
    );
}

#[tokio::test]
async fn file_service_persists_media_metadata_and_relation_for_upload() {
    let storage: Arc<dyn StorageBackend> = Arc::new(MemoryStorage::default());
    let repository = Arc::new(ContractFileRepository::default());
    let service = FileService::new(storage, test_filesystem_config(), repository.clone(), None);
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000003").unwrap();
    let cover_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Image,
        "videos",
        FileMediaRole::Cover,
        0,
        FileVariantType::VideoCover,
        82,
        source_uuid,
    );
    service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "videos".to_string(),
                filename: "cover.jpg".to_string(),
                client_file_id: cover_file_id.clone(),
                encrypt_type: AttachmentEncryptType::None,
                content_type: Some(FileContentType::Image),
                md5: None,
                encryption_key: None,
                media_metadata: None,
                media_relation: None,
            },
            b"cover-bytes".to_vec(),
        )
        .await
        .expect("cover upload should pass");

    let client_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "videos",
        FileMediaRole::Original,
        1,
        FileVariantType::Original,
        0,
        source_uuid,
    );

    service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "videos".to_string(),
                filename: "clip.mp4".to_string(),
                client_file_id: client_file_id.clone(),
                encrypt_type: AttachmentEncryptType::None,
                content_type: Some(FileContentType::Video),
                md5: None,
                encryption_key: None,
                media_metadata: Some(FileMediaMetadataDto {
                    duration_ms: Some(12_345),
                    width: Some(1920),
                    height: Some(1080),
                    bitrate: Some(2_500_000),
                    frame_rate: Some(29.97),
                    video_codec: Some("h264".to_string()),
                    audio_codec: Some("aac".to_string()),
                    container: Some("mp4".to_string()),
                    rotation_degrees: Some(0),
                }),
                media_relation: Some(FileMediaRelationDto {
                    media_role: Some(FileMediaRole::Original),
                    relation_flags: Some(1),
                    variant_type: Some(FileVariantType::Original),
                    variant_param_hash: Some(0),
                    source_uuid: Some(source_uuid.to_string()),
                    source_file_id: None,
                    cover_file_id: Some(cover_file_id.clone()),
                    cover_params_json: Some(r#"{"quality":82}"#.to_string()),
                }),
            },
            b"video-bytes".to_vec(),
        )
        .await
        .expect("metadata upload should pass");

    let stored = repository
        .find_by_file_id(&client_file_id)
        .await
        .expect("repository lookup should work")
        .expect("file entity should be stored");
    assert_eq!(
        stored.cover_file_id.as_deref(),
        Some(cover_file_id.as_str())
    );
    assert_eq!(
        stored.cover_params_json.as_deref(),
        Some(r#"{"quality":82}"#)
    );
    assert!(stored
        .media_metadata_json
        .as_deref()
        .unwrap_or_default()
        .contains("\"duration_ms\":12345"));

    let media_info = service
        .get_file_media_info(&client_file_id)
        .await
        .expect("media info should be readable");
    assert_eq!(
        media_info
            .media_metadata
            .and_then(|value| value.duration_ms),
        Some(12_345)
    );
    assert_eq!(
        media_info
            .media_relation
            .and_then(|value| value.cover_file_id),
        Some(cover_file_id)
    );
}

#[tokio::test]
async fn file_service_marks_cover_pending_until_video_upload_links_it() {
    let storage: Arc<dyn StorageBackend> = Arc::new(MemoryStorage::default());
    let repository = Arc::new(ContractFileRepository::default());
    let service = FileService::new(storage, test_filesystem_config(), repository.clone(), None);
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000006").unwrap();
    let cover_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Image,
        "videos",
        FileMediaRole::Cover,
        0,
        FileVariantType::VideoCover,
        82,
        source_uuid,
    );
    service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "videos".to_string(),
                filename: "cover.jpg".to_string(),
                client_file_id: cover_file_id.clone(),
                encrypt_type: AttachmentEncryptType::None,
                content_type: Some(FileContentType::Image),
                md5: None,
                encryption_key: None,
                media_metadata: None,
                media_relation: None,
            },
            b"cover-bytes".to_vec(),
        )
        .await
        .expect("cover upload should pass");

    let pending_cover = repository
        .find_by_file_id(&cover_file_id)
        .await
        .expect("repository lookup should work")
        .expect("cover should be stored");
    assert_eq!(
        pending_cover.processing_status.as_deref(),
        Some("pending_linked")
    );
    assert!(pending_cover.source_file_id.is_none());

    let video_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "videos",
        FileMediaRole::Original,
        1,
        FileVariantType::Original,
        0,
        source_uuid,
    );
    service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "videos".to_string(),
                filename: "clip.mp4".to_string(),
                client_file_id: video_file_id.clone(),
                encrypt_type: AttachmentEncryptType::None,
                content_type: Some(FileContentType::Video),
                md5: None,
                encryption_key: None,
                media_metadata: None,
                media_relation: Some(FileMediaRelationDto {
                    media_role: Some(FileMediaRole::Original),
                    relation_flags: Some(1),
                    variant_type: Some(FileVariantType::Original),
                    variant_param_hash: Some(0),
                    source_uuid: Some(source_uuid.to_string()),
                    source_file_id: None,
                    cover_file_id: Some(cover_file_id.clone()),
                    cover_params_json: None,
                }),
            },
            b"video-bytes".to_vec(),
        )
        .await
        .expect("video upload should link the cover");

    let linked_cover = repository
        .find_by_file_id(&cover_file_id)
        .await
        .expect("repository lookup should work")
        .expect("cover should still be stored");
    assert_eq!(linked_cover.processing_status.as_deref(), Some("completed"));
    assert_eq!(
        linked_cover.source_file_id.as_deref(),
        Some(video_file_id.as_str())
    );
}

#[tokio::test]
async fn file_service_cleans_up_expired_unlinked_cover_files() {
    let storage = Arc::new(MemoryStorage::default());
    let repository = Arc::new(ContractFileRepository::default());
    let service = FileService::new(
        storage.clone(),
        test_filesystem_config(),
        repository.clone(),
        None,
    );
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000007").unwrap();
    let cover_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Image,
        "videos",
        FileMediaRole::Cover,
        0,
        FileVariantType::VideoCover,
        82,
        source_uuid,
    );
    service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "videos".to_string(),
                filename: "cover.jpg".to_string(),
                client_file_id: cover_file_id.clone(),
                encrypt_type: AttachmentEncryptType::None,
                content_type: Some(FileContentType::Image),
                md5: None,
                encryption_key: None,
                media_metadata: None,
                media_relation: None,
            },
            b"cover-bytes".to_vec(),
        )
        .await
        .expect("cover upload should pass");

    assert!(storage
        .exists("videos", &cover_file_id)
        .await
        .expect("storage exists should work"));

    let removed = service
        .cleanup_pending_media_covers(tenant(), chrono::Duration::zero())
        .await
        .expect("cleanup should pass");
    assert_eq!(removed, 1);
    assert!(!storage
        .exists("videos", &cover_file_id)
        .await
        .expect("storage exists should work"));

    let deleted_cover = repository
        .find_by_file_id(&cover_file_id)
        .await
        .expect("repository lookup should work")
        .expect("soft-deleted cover should remain queryable by id");
    assert!(deleted_cover.deleted_at.is_some());
}

#[tokio::test]
async fn file_service_rejects_video_has_cover_when_cover_is_missing() {
    let storage: Arc<dyn StorageBackend> = Arc::new(MemoryStorage::default());
    let repository = Arc::new(ContractFileRepository::default());
    let service = FileService::new(storage, test_filesystem_config(), repository, None);
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000004").unwrap();
    let client_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "videos",
        FileMediaRole::Original,
        1,
        FileVariantType::Original,
        0,
        source_uuid,
    );

    let err = service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "videos".to_string(),
                filename: "clip.mp4".to_string(),
                client_file_id,
                encrypt_type: AttachmentEncryptType::None,
                content_type: Some(FileContentType::Video),
                md5: None,
                encryption_key: None,
                media_metadata: None,
                media_relation: Some(FileMediaRelationDto {
                    media_role: Some(FileMediaRole::Original),
                    relation_flags: Some(1),
                    variant_type: Some(FileVariantType::Original),
                    variant_param_hash: Some(0),
                    source_uuid: Some(source_uuid.to_string()),
                    source_file_id: None,
                    cover_file_id: Some("missing-cover-id".to_string()),
                    cover_params_json: None,
                }),
            },
            b"video-bytes".to_vec(),
        )
        .await
        .expect_err("missing cover should be rejected");

    assert_eq!(err.code, mp_server::errors::ErrorCode::InvalidParams);
    assert!(err
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("media_cover_not_found"));
}

#[tokio::test]
async fn file_service_rejects_v5_media_client_file_id_with_wrong_bucket() {
    let storage: Arc<dyn StorageBackend> = Arc::new(MemoryStorage::default());
    let repository = Arc::new(ContractFileRepository::default());
    let service = FileService::new(storage, test_filesystem_config(), repository, None);
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000001").unwrap();
    let client_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "videos",
        FileMediaRole::Original,
        1,
        FileVariantType::Original,
        0,
        source_uuid,
    );

    let error = service
        .upload_file(
            1001,
            tenant(),
            UploadRequest {
                bucket: "other".to_string(),
                filename: "clip.mp4".to_string(),
                client_file_id,
                encrypt_type: AttachmentEncryptType::None,
                content_type: Some(FileContentType::Video),
                md5: None,
                encryption_key: None,
                media_metadata: None,
                media_relation: None,
            },
            b"video-bytes".to_vec(),
        )
        .await
        .expect_err("bucket mismatch should be rejected");

    assert_eq!(error.code, mp_server::errors::ErrorCode::InvalidParams);
    assert!(error
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("bucket mismatch"));
}

#[tokio::test]
async fn confirm_upload_without_metadata_preserves_presigned_metadata() {
    let storage = Arc::new(MemoryStorage::default());
    let repository = Arc::new(ContractFileRepository::default());
    let service = FileService::new(
        storage.clone(),
        direct_s3_test_filesystem_config(),
        repository.clone(),
        None,
    );
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000005").unwrap();
    let client_file_id = generate_file_id_v5(
        id_namespace(),
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "videos",
        FileMediaRole::Original,
        0,
        FileVariantType::Original,
        0,
        source_uuid,
    );

    service
        .get_presigned_upload_url(
            1001,
            tenant(),
            mp_server::models::file::PresignedUploadRequest {
                bucket: "videos".to_string(),
                filename: "clip.mp4".to_string(),
                client_file_id: client_file_id.clone(),
                size: 11,
                md5: None,
                encrypt_type: AttachmentEncryptType::None,
                encryption_key: None,
                expires_in: Some(300),
                media_metadata: Some(FileMediaMetadataDto {
                    duration_ms: Some(999),
                    width: Some(640),
                    height: Some(360),
                    bitrate: None,
                    frame_rate: None,
                    video_codec: Some("h264".to_string()),
                    audio_codec: None,
                    container: Some("mp4".to_string()),
                    rotation_degrees: Some(0),
                }),
                media_relation: Some(FileMediaRelationDto {
                    media_role: Some(FileMediaRole::Original),
                    relation_flags: Some(0),
                    variant_type: Some(FileVariantType::Original),
                    variant_param_hash: Some(0),
                    source_uuid: Some(source_uuid.to_string()),
                    source_file_id: None,
                    cover_file_id: None,
                    cover_params_json: None,
                }),
            },
        )
        .await
        .expect("presigned init should persist metadata");
    storage
        .upload(
            "videos",
            &client_file_id,
            b"video-bytes".to_vec(),
            Some("video/mp4"),
        )
        .await
        .expect("storage object should exist before confirm");

    service
        .confirm_upload(mp_server::models::file::ConfirmUploadRequest {
            bucket: "videos".to_string(),
            file_id: client_file_id.clone(),
            etag: None,
            media_metadata: None,
            media_relation: None,
        })
        .await
        .expect("confirm without metadata should pass");

    let stored = repository
        .find_by_file_id(&client_file_id)
        .await
        .expect("repository lookup should work")
        .expect("file entity should exist");
    assert!(stored
        .media_metadata_json
        .as_deref()
        .unwrap_or_default()
        .contains("\"duration_ms\":999"));
    assert_eq!(stored.media_role.as_deref(), Some("original"));
    assert_eq!(
        stored.source_uuid.as_deref(),
        Some(source_uuid.to_string().as_str())
    );
}
