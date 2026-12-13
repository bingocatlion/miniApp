use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock as StdRwLock};
use std::task::{Context, Poll};

use async_trait::async_trait;
use chrono::Utc;
use im_protocol::{
    protocol::{
        ApiMethodId, FileCheckMd5Request, FileCheckMd5Response, FileConfirmMultipartRequest,
        FileConfirmMultipartResponse, FileConfirmUploadRequest, FileConfirmUploadResponse,
        FileContentTypeValue, FileDownloadRequest, FileDownloadResponse, FileEncryptTypeValue,
        FileGetFsConfigRequest, FileGetFsConfigResponse, FileIdFormatValue, FileMediaMetadata,
        FileMediaRelation, FileMediaRoleValue, FileMultipartAbortRequest,
        FileMultipartAbortResponse, FileMultipartCompleteRequest, FileMultipartCompleteResponse,
        FileMultipartInitRequest, FileMultipartInitResponse, FileMultipartUploadPartRequest,
        FileMultipartUploadPartResponse, FilePartInfo, FilePresignedDownloadRequest,
        FilePresignedDownloadResponse, FilePresignedMultipartInitRequest,
        FilePresignedMultipartInitResponse, FilePresignedMultipartRefreshRequest,
        FilePresignedMultipartRefreshResponse, FilePresignedUploadRequest,
        FilePresignedUploadResponse, FileStorageModeValue, FileUploadRequest, FileUploadResponse,
        FileVariantTypeValue,
    },
    rpc_context::RpcContext,
};
use mp_server::{
    config::{BucketConfig, BucketPolicy, FileSystemConfig, LocalStorageConfig, StorageModeConfig},
    messaging::{
        connection_manager::ConnectionManager,
        file_gateway_handlers::register_file_handlers,
        gateway::{
            audit::GatewayAuditLogger,
            method_registry::MethodRegistry,
            rate_limiter::{RateLimitConfig, RateLimiter},
        },
    },
    models::file::{
        generate_file_id_v5, AttachmentEncryptType, FileContentType, FileMediaRole, FileVariantType,
    },
    repository::{
        FileEntity, FileFilter, FileRepository, NewFileEntity, NewUserEntity, PagedResult,
        Pagination, RepositoryError, UpdateFileEntity, UpdateUserEntity, UploadStatus, UserEntity,
        UserFilter, UserRepository,
    },
    services::FileService,
    storage::{
        FileMetadata, PartInfo, PresignedUrl, RangeDownloadResult, StorageBackend, StorageError,
        StorageResult,
    },
};
use prost::Message;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Default)]
struct RpcFileRepository {
    files: Mutex<HashMap<String, FileEntity>>,
}

#[async_trait]
impl FileRepository for RpcFileRepository {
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
        tenant_id: Uuid,
        bucket: &str,
        md5: &str,
    ) -> Result<Option<FileEntity>, RepositoryError> {
        Ok(self
            .files
            .lock()
            .unwrap()
            .values()
            .find(|file| {
                file.tenant_id == tenant_id
                    && file.bucket == bucket
                    && file.md5_hash == md5
                    && file.upload_status == UploadStatus::Completed
            })
            .cloned())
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
        if let Some(upload_status) = update.upload_status {
            file.upload_status = upload_status;
        }
        if let Some(media_metadata_json) = update.media_metadata_json {
            file.media_metadata_json = Some(media_metadata_json);
        }
        Ok(file.clone())
    }

    async fn update_uploaded_parts(&self, _id: Uuid, _count: i32) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn soft_delete(&self, _id: Uuid) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list(
        &self,
        filter: FileFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        let items: Vec<FileEntity> = self
            .files
            .lock()
            .expect("repository mutex should not be poisoned")
            .values()
            .filter(|file| {
                filter
                    .tenant_id
                    .is_none_or(|tenant_id| file.tenant_id == tenant_id)
                    && file.deleted_at.is_none()
            })
            .cloned()
            .collect();
        Ok(PagedResult::new(
            items.clone(),
            items.len() as i64,
            &pagination,
        ))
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
struct RpcUserRepository {
    users: StdRwLock<HashMap<i64, UserEntity>>,
}

impl RpcUserRepository {
    fn insert(&self, user: UserEntity) {
        self.users
            .write()
            .expect("user repository lock should not be poisoned")
            .insert(user.id, user);
    }
}

#[async_trait]
impl UserRepository for RpcUserRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .users
            .read()
            .expect("user repository lock should not be poisoned")
            .get(&id)
            .cloned())
    }

    async fn find_by_username_global(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .users
            .read()
            .expect("user repository lock should not be poisoned")
            .values()
            .find(|user| user.username == username)
            .cloned())
    }

    async fn find_by_username(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .users
            .read()
            .expect("user repository lock should not be poisoned")
            .values()
            .find(|user| user.tenant_id == tenant_id && user.username == username)
            .cloned())
    }

    async fn find_by_email(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .users
            .read()
            .expect("user repository lock should not be poisoned")
            .values()
            .find(|user| user.tenant_id == tenant_id && user.email == email)
            .cloned())
    }

    async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
        let now = Utc::now();
        let entity = UserEntity {
            id: user.id,
            tenant_id: user.tenant_id,
            username: user.username,
            email: user.email,
            password_hash: user.password_hash,
            real_name: user.real_name,
            avatar: user.avatar,
            phone: user.phone,
            is_active: user.is_active,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        self.insert(entity.clone());
        Ok(entity)
    }

    async fn update(
        &self,
        id: i64,
        _update: UpdateUserEntity,
    ) -> Result<UserEntity, RepositoryError> {
        self.find_by_id(id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound("user not found".to_string()))
    }

    async fn update_username(
        &self,
        id: i64,
        _username: &str,
    ) -> Result<UserEntity, RepositoryError> {
        self.find_by_id(id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound("user not found".to_string()))
    }

    async fn soft_delete(&self, _id: i64) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list(
        &self,
        _filter: UserFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<UserEntity>, RepositoryError> {
        Ok(PagedResult::new(Vec::new(), 0, &pagination))
    }

    async fn username_exists(
        &self,
        _tenant_id: Uuid,
        _username: &str,
    ) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn email_exists(&self, _tenant_id: Uuid, _email: &str) -> Result<bool, RepositoryError> {
        Ok(false)
    }
}

#[derive(Default)]
struct RpcMemoryStorage {
    objects: Mutex<HashMap<(String, String), Vec<u8>>>,
    multipart: Mutex<HashSet<(String, String, String)>>,
}

#[async_trait]
impl StorageBackend for RpcMemoryStorage {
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

    async fn generate_presigned_upload_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        Ok(test_presigned_url(bucket, file_id, "PUT", "", expires_in))
    }

    async fn generate_presigned_download_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        Ok(test_presigned_url(bucket, file_id, "GET", "", expires_in))
    }

    async fn generate_presigned_part_url(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        Ok(test_presigned_url(
            bucket,
            file_id,
            "PUT",
            &format!("?uploadId={upload_id}&partNumber={part_number}"),
            expires_in,
        ))
    }

    async fn list_parts(
        &self,
        _bucket: &str,
        _file_id: &str,
        _upload_id: &str,
    ) -> Result<Vec<PartInfo>, StorageError> {
        Ok(Vec::new())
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
            base_path: "/tmp/mp-file-v5-rpc".to_string(),
            buckets: vec![BucketConfig {
                name: "videos".to_string(),
                policy: BucketPolicy::Private,
            }],
        },
        ..FileSystemConfig::default()
    }
}

fn context(method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("file-rpc-test".to_string())
        .session_id(1)
        .device_id(2001)
        .user_id(Some(1001))
        .app_id(Some(42))
        .request_id(1)
        .method_id(method_id)
        .build()
}

fn registry(file_service: FileService, user_repo: Arc<dyn UserRepository>) -> MethodRegistry {
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    let connection_manager = Arc::new(ConnectionManager::new());
    connection_manager.set_protocol_user_id(1001_i64, 1001_i64);
    register_file_handlers(
        &mut registry,
        Arc::new(RwLock::new(file_service)),
        connection_manager,
        user_repo,
    );
    registry
}

fn user_repo() -> Arc<RpcUserRepository> {
    let repo = Arc::new(RpcUserRepository::default());
    let now = Utc::now();
    repo.insert(UserEntity {
        id: 1001,
        tenant_id: Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f100001").unwrap(),
        username: "rpc-user".to_string(),
        email: "rpc-user@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: None,
        phone: None,
        is_active: true,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    });
    repo
}

#[test]
fn file_upload_and_download_rpc_return_persisted_v5_media_metadata() {
    let storage: Arc<dyn StorageBackend> = Arc::new(RpcMemoryStorage::default());
    let repository = Arc::new(RpcFileRepository::default());
    let file_service = FileService::new(storage, test_filesystem_config(), repository, None);
    let registry = registry(file_service, user_repo());
    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000201").unwrap();
    let client_file_id = generate_file_id_v5(
        mp_server::config::get_default_app_id(),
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
    let upload_method = ApiMethodId::ApiFileUpload as i32;
    let upload_raw = registry
        .handle_request(
            &context(upload_method),
            upload_method,
            &FileUploadRequest {
                bucket: "videos".to_string(),
                filename: "clip.mp4".to_string(),
                data: b"rpc video bytes".to_vec(),
                md5: None,
                encrypt_type: Some(FileEncryptTypeValue::FileEncryptTypeNone as i32),
                content_type: Some(FileContentTypeValue::FileContentTypeVideo as i32),
                encryption_key: None,
                client_file_id: client_file_id.clone(),
                media_metadata: Some(FileMediaMetadata {
                    duration_ms: Some(12_000),
                    width: Some(1920),
                    height: Some(1080),
                    bitrate: Some(2_400_000),
                    frame_rate: Some(30.0),
                    video_codec: Some("h264".to_string()),
                    audio_codec: Some("aac".to_string()),
                    container: Some("mp4".to_string()),
                    rotation_degrees: Some(0),
                }),
                media_relation: Some(FileMediaRelation {
                    media_role: FileMediaRoleValue::FileMediaRoleOriginal as i32,
                    relation_flags: 0,
                    variant_type: FileVariantTypeValue::FileVariantTypeOriginal as i32,
                    variant_param_hash: 0,
                    source_uuid: source_uuid.to_string(),
                    source_file_id: None,
                    cover_file_id: None,
                    cover_params_json: None,
                }),
                conversation: None,
            }
            .encode_to_vec(),
        )
        .expect("file.upload should succeed");
    let upload = FileUploadResponse::decode(upload_raw.as_slice()).unwrap();
    assert_eq!(upload.file_id, client_file_id);
    assert_eq!(
        upload
            .media_metadata
            .and_then(|metadata| metadata.duration_ms),
        Some(12_000)
    );
    let upload_relation = upload.media_relation.expect("upload relation");
    assert_eq!(upload_relation.source_uuid, source_uuid.to_string());
    assert_eq!(
        upload_relation.media_role,
        FileMediaRoleValue::FileMediaRoleOriginal as i32
    );
    assert_eq!(
        upload.file_id_meta.and_then(|meta| meta.source_uuid),
        Some(source_uuid.to_string())
    );

    let download_method = ApiMethodId::ApiFileDownload as i32;
    let download_raw = registry
        .handle_request(
            &context(download_method),
            download_method,
            &FileDownloadRequest {
                file_id: client_file_id.clone(),
                bucket: Some("videos".to_string()),
                range_start: None,
                range_end: None,
            }
            .encode_to_vec(),
        )
        .expect("file.download should succeed");
    let download = FileDownloadResponse::decode(download_raw.as_slice()).unwrap();
    assert_eq!(download.data, b"rpc video bytes");
    assert_eq!(
        download
            .media_metadata
            .and_then(|metadata| metadata.duration_ms),
        Some(12_000)
    );
    assert_eq!(
        download.media_relation.map(|relation| relation.source_uuid),
        Some(source_uuid.to_string())
    );

    let range_raw = registry
        .handle_request(
            &context(download_method),
            download_method,
            &FileDownloadRequest {
                file_id: client_file_id,
                bucket: Some("videos".into()),
                range_start: Some(10),
                range_end: Some(99),
            }
            .encode_to_vec(),
        )
        .expect("file.download should return the available inclusive range");
    let range = FileDownloadResponse::decode(range_raw.as_slice()).unwrap();
    assert_eq!(range.data, b"bytes");
    assert!(range.is_partial);
    assert_eq!(range.range_start, Some(10));
    assert_eq!(range.range_end, Some(14));
    assert_eq!(range.total_size, Some(15));
    assert_eq!(
        range.media_relation.map(|relation| relation.source_uuid),
        Some(source_uuid.to_string())
    );
}

/// Dispatches a file request through the compatibility registry.
fn file_rpc<Response: Message + Default>(
    registry: &MethodRegistry,
    method: ApiMethodId,
    request: impl Message,
) -> Response {
    let method_id = method as i32;
    let bytes = registry
        .handle_request(&context(method_id), method_id, &request.encode_to_vec())
        .expect("file RPC should succeed");
    Response::decode(bytes.as_slice()).expect("valid file RPC response")
}

/// Verifies the four registered lifecycle methods against the existing file service.
#[test]
fn file_multipart_rpc_preserves_v5_metadata_and_final_storage_status() {
    let storage = Arc::new(RpcMemoryStorage::default());
    let repository = Arc::new(RpcFileRepository::default());
    let config = test_filesystem_config();
    let part_size = config.upload.part_size;
    let file_service = FileService::new(storage.clone(), config, repository.clone(), None);
    let registry = registry(file_service, user_repo());
    let initialize = || {
        let source_uuid = Uuid::new_v4();
        let file_id = generate_file_id_v5(
            mp_server::config::get_default_app_id(),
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
        let response: FileMultipartInitResponse = file_rpc(
            &registry,
            ApiMethodId::ApiFileMultipartInit,
            FileMultipartInitRequest {
                bucket: "videos".into(),
                filename: "clip.mp4".into(),
                size: 3,
                client_file_id: file_id.clone(),
                ..Default::default()
            },
        );
        assert_eq!(response.file_id, file_id);
        assert_eq!(response.part_size, part_size);
        assert_eq!(response.total_parts, 1);
        assert_eq!(
            response.storage_mode(),
            FileStorageModeValue::FileStorageModeLocal
        );
        assert_eq!(
            response.media_relation.as_ref().unwrap().source_uuid,
            source_uuid.to_string(),
        );
        response
    };

    let completed_session = initialize();
    let uploaded: FileMultipartUploadPartResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFileMultipartUploadPart,
        FileMultipartUploadPartRequest {
            file_id: completed_session.file_id.clone(),
            upload_id: completed_session.upload_id.clone(),
            part_number: 1,
            part_data: b"mp4".to_vec(),
        },
    );
    let part = uploaded.part.expect("uploaded part");
    assert_eq!(part.part_number, 1);
    assert_eq!(part.etag, format!("{:x}", md5::compute(b"mp4")));
    assert_eq!(part.size, Some(3));
    let completed: FileMultipartCompleteResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFileMultipartComplete,
        FileMultipartCompleteRequest {
            file_id: completed_session.file_id.clone(),
            upload_id: completed_session.upload_id,
            bucket: "videos".into(),
            parts: vec![part],
        },
    );
    assert_eq!(completed.file_id, completed_session.file_id);
    assert_eq!(
        completed.storage_path,
        format!("videos/{}", completed.file_id)
    );
    assert_eq!(
        completed.storage_mode(),
        FileStorageModeValue::FileStorageModeLocal
    );

    let canceled_session = initialize();
    let canceled: FileMultipartAbortResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFileMultipartAbort,
        FileMultipartAbortRequest {
            file_id: canceled_session.file_id.clone(),
            upload_id: canceled_session.upload_id,
            bucket: "videos".into(),
        },
    );
    assert!(canceled.success);
    assert!(storage.multipart.lock().unwrap().is_empty());
    let rows = repository.files.lock().unwrap();
    assert_eq!(
        rows[&completed.file_id].upload_status,
        UploadStatus::Completed
    );
    assert_eq!(
        rows[&canceled_session.file_id].upload_status,
        UploadStatus::Failed
    );
}

/// Returns a predictable object-store URL for the compatibility RPC fixture.
fn test_presigned_url(
    bucket: &str,
    file_id: &str,
    method: &str,
    query: &str,
    expires_in: u64,
) -> PresignedUrl {
    PresignedUrl {
        url: format!("https://files.example.test/{bucket}/{file_id}{query}"),
        expires_at: 1_700_000_000 + expires_in as i64,
        method: method.into(),
    }
}

/// Runs native direct-storage and repository flows through the configured Wire2 method registry.
#[test]
fn file_access_rpc_round_trips_signed_operations_and_scoped_lookup() {
    let mut config = test_filesystem_config();
    config.storage_mode = StorageModeConfig::DirectS3;
    config.s3.buckets = config.local.buckets.clone();
    let storage = Arc::new(RpcMemoryStorage::default());
    let repository = Arc::new(RpcFileRepository::default());
    let registry = registry(
        FileService::new(storage.clone(), config.clone(), repository, None),
        user_repo(),
    );
    for (method, name, mutating) in [
        (ApiMethodId::ApiFileGetFsConfig, "file.getFsConfig", false),
        (ApiMethodId::ApiFileCheckMd5, "file.checkMd5", false),
        (ApiMethodId::ApiFileUpload, "file.upload", true),
        (ApiMethodId::ApiFileDownload, "file.download", false),
        (
            ApiMethodId::ApiFileMultipartInit,
            "file.multipartInit",
            true,
        ),
        (
            ApiMethodId::ApiFileMultipartUploadPart,
            "file.multipartUploadPart",
            true,
        ),
        (
            ApiMethodId::ApiFileMultipartComplete,
            "file.multipartComplete",
            true,
        ),
        (
            ApiMethodId::ApiFileMultipartAbort,
            "file.multipartAbort",
            true,
        ),
        (
            ApiMethodId::ApiFilePresignedUpload,
            "file.presignedUpload",
            true,
        ),
        (
            ApiMethodId::ApiFilePresignedDownload,
            "file.presignedDownload",
            false,
        ),
        (
            ApiMethodId::ApiFilePresignedMultipartInit,
            "file.presignedMultipartInit",
            true,
        ),
        (
            ApiMethodId::ApiFilePresignedMultipartRefresh,
            "file.presignedMultipartRefresh",
            true,
        ),
        (
            ApiMethodId::ApiFileConfirmUpload,
            "file.confirmUpload",
            true,
        ),
        (
            ApiMethodId::ApiFileConfirmMultipart,
            "file.confirmMultipart",
            true,
        ),
    ] {
        let metadata = registry
            .get_meta(method as i32)
            .expect("registered file method");
        assert_eq!(metadata.name, name);
        assert_eq!(metadata.mutating, mutating);
        assert!(metadata.requires_auth);
        assert_eq!(metadata.revoke_time_limit, None);
    }
    let fs: FileGetFsConfigResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFileGetFsConfig,
        FileGetFsConfigRequest {},
    );
    assert_eq!(
        fs.storage_mode(),
        FileStorageModeValue::FileStorageModeDirectS3
    );
    assert_eq!(
        fs.file_id_format(),
        FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket
    );
    assert_eq!(fs.buckets[0].name, "videos");

    let new_id = || {
        generate_file_id_v5(
            mp_server::config::get_default_app_id(),
            1001,
            AttachmentEncryptType::None,
            FileContentType::Video,
            "videos",
            FileMediaRole::Original,
            0,
            FileVariantType::Original,
            0,
            Uuid::new_v4(),
        )
    };
    let uploaded: FilePresignedUploadResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFilePresignedUpload,
        FilePresignedUploadRequest {
            bucket: "videos".into(),
            filename: "clip.mp4".into(),
            size: 3,
            md5: Some("fixture-checksum".into()),
            client_file_id: new_id(),
            expires_in: Some(30),
            ..Default::default()
        },
    );
    assert_eq!(uploaded.method, "PUT");
    assert_eq!(uploaded.expires_at, 1_700_000_030);
    storage
        .objects
        .lock()
        .unwrap()
        .insert(("videos".into(), uploaded.file_id.clone()), b"mp4".to_vec());
    let confirmed: FileConfirmUploadResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFileConfirmUpload,
        FileConfirmUploadRequest {
            bucket: "videos".into(),
            file_id: uploaded.file_id.clone(),
            ..Default::default()
        },
    );
    assert_eq!(confirmed.status, "completed");
    assert_eq!(
        confirmed.message,
        Some(format!("videos/{}", uploaded.file_id))
    );
    let md5: FileCheckMd5Response = file_rpc(
        &registry,
        ApiMethodId::ApiFileCheckMd5,
        FileCheckMd5Request {
            bucket: "videos".into(),
            md5: "fixture-checksum".into(),
        },
    );
    assert!(md5.exists);
    assert_eq!(md5.file_id.as_deref(), Some(uploaded.file_id.as_str()));
    let downloaded: FilePresignedDownloadResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFilePresignedDownload,
        FilePresignedDownloadRequest {
            bucket: "videos".into(),
            file_id: uploaded.file_id,
            expires_in: Some(42),
        },
    );
    assert_eq!(downloaded.method, "GET");
    assert_eq!(downloaded.expires_at, 1_700_000_042);
    assert!(downloaded
        .download_url
        .starts_with("https://files.example.test/videos/"));

    let started: FilePresignedMultipartInitResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFilePresignedMultipartInit,
        FilePresignedMultipartInitRequest {
            bucket: "videos".into(),
            filename: "clip.mp4".into(),
            size: config.upload.part_size as i64 + 1,
            client_file_id: new_id(),
            expires_in: Some(30),
            ..Default::default()
        },
    );
    assert_eq!(started.total_parts, 2);
    assert_eq!(started.part_urls.len(), 2);
    let refreshed: FilePresignedMultipartRefreshResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFilePresignedMultipartRefresh,
        FilePresignedMultipartRefreshRequest {
            bucket: "videos".into(),
            file_id: started.file_id.clone(),
            upload_id: started.upload_id.clone(),
            part_numbers: vec![2],
            expires_in: Some(45),
        },
    );
    assert_eq!(refreshed.part_urls.len(), 1);
    assert_eq!(refreshed.part_urls[0].part_number, 2);
    assert_eq!(refreshed.part_urls[0].expires_at, 1_700_000_045);
    let completed: FileConfirmMultipartResponse = file_rpc(
        &registry,
        ApiMethodId::ApiFileConfirmMultipart,
        FileConfirmMultipartRequest {
            bucket: "videos".into(),
            file_id: started.file_id.clone(),
            upload_id: started.upload_id,
            parts: vec![FilePartInfo {
                part_number: 1,
                etag: "fixture-etag".into(),
                size: None,
            }],
            ..Default::default()
        },
    );
    assert_eq!(completed.status, "completed");
    assert_eq!(
        completed.message,
        Some(format!("videos/{}", started.file_id))
    );
}
