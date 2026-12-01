//! Platform identity and storage adapter for the shared legacy upload RPCs.

use std::future::Future;
use std::sync::Arc;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    FileMultipartCompleteRequest, FileMultipartUploadPartRequest, FilePartInfo,
};
use im_protocol::rpc_context::RpcContext;
use mp_im::protocol::file_multipart::MultipartUploadSession;
use mp_im::protocol::file_transfer::FileTransferActor;
use mp_im::protocol::legacy_upload::{legacy_upload_handlers, LegacyUploadHost};
use tokio::io::AsyncReadExt;
use tokio::sync::RwLock;

use crate::errors::{AppError, ErrorCode};
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::file_gateway_handlers::to_proto_storage_mode;
use crate::messaging::gateway::method_registry::MethodRegistry;
use crate::models::file::{
    generate_file_id, AttachmentEncryptType, CompleteMultipartRequest, FileContentType,
    InitMultipartRequest, PartInfoDto, UploadPartRequest,
};
use crate::repository::{RepositoryError, UserRepository};
use crate::services::file::FileService;

struct UploadCompatDeps {
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
}

/// Converts a platform file or storage error to its existing RPC status.
fn map_app_error(err: AppError) -> ProtocolError {
    let code = err.code.http_status().as_u16() as i32;
    let message = err
        .message
        .unwrap_or_else(|| err.code.i18n_key().to_string());
    ProtocolError::RpcError { code, message }
}

/// Converts a platform account lookup failure to its existing RPC status.
fn map_repository_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

/// Creates the isolated runtime for synchronous compatibility dispatch.
fn build_runtime() -> ProtocolResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))
}

/// Runs a platform storage operation outside any active async runtime.
fn block_on_app<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, AppError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = build_runtime()?;
        runtime.block_on(future).map_err(map_app_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "app runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

/// Runs an account lookup outside any active async runtime.
fn block_on_repo<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = build_runtime()?;
        runtime.block_on(future).map_err(map_repository_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "repo runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

impl LegacyUploadHost for UploadCompatDeps {
    /// Resolves the protocol user to the platform's tenant and storage account.
    fn actor(&self, context: &RpcContext) -> ProtocolResult<FileTransferActor> {
        let protocol_user_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
        let user_id = self
            .connection_manager
            .get_user_id_by_protocol_id(protocol_user_id)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 404,
                message: "protocol user mapping not found".into(),
            })?;
        let user = block_on_repo(self.user_repo.find_by_id(user_id))?.ok_or_else(|| {
            ProtocolError::RpcError {
                code: 404,
                message: "user not found".into(),
            }
        })?;
        Ok(FileTransferActor {
            tenant_id: user.tenant_id,
            user_id,
        })
    }

    /// Reports the bucket names in the current storage configuration.
    fn buckets(&self) -> ProtocolResult<Vec<String>> {
        block_on_app(async {
            let service = self.file_service.read().await;
            Ok(service
                .get_fs_config()
                .buckets
                .into_iter()
                .map(|bucket| bucket.name)
                .collect())
        })
    }

    /// Starts the legacy provisional upload with a platform-generated file ID.
    fn start(
        &self,
        actor: FileTransferActor,
        bucket: &str,
        client_file_id: &str,
    ) -> ProtocolResult<MultipartUploadSession> {
        block_on_app(async {
            let service = self.file_service.read().await;
            let session = service
                .init_multipart(
                    actor.user_id,
                    actor.tenant_id,
                    InitMultipartRequest {
                        bucket: bucket.into(),
                        filename: format!("upload_compat_{client_file_id}"),
                        client_file_id: generate_file_id(
                            crate::services::file::file_id_namespace(),
                            actor.user_id,
                            AttachmentEncryptType::None,
                            FileContentType::Unknown,
                            bucket,
                        ),
                        size: 1,
                        encrypt_type: AttachmentEncryptType::None,
                        md5: None,
                        encryption_key: None,
                        media_metadata: None,
                        media_relation: None,
                    },
                )
                .await?;
            let storage_mode = to_proto_storage_mode(&service.get_fs_config().storage_mode);
            Ok(MultipartUploadSession {
                file_id: session.file_id,
                upload_id: session.upload_id,
                part_size: session.part_size,
                total_parts: session.total_parts,
                storage_mode,
                media_relation: None,
            })
        })
    }

    /// Writes a part through the existing platform multipart operation.
    fn save_part(&self, request: FileMultipartUploadPartRequest) -> ProtocolResult<FilePartInfo> {
        block_on_app(async {
            let service = self.file_service.read().await;
            let part = service
                .upload_part(
                    UploadPartRequest {
                        file_id: request.file_id,
                        upload_id: request.upload_id,
                        part_number: request.part_number,
                    },
                    request.part_data,
                )
                .await?;
            Ok(FilePartInfo {
                part_number: part.part_number,
                etag: part.etag,
                size: part.size,
            })
        })
    }

    /// Completes the platform upload and commits its file record.
    fn complete(&self, request: FileMultipartCompleteRequest) -> ProtocolResult<()> {
        block_on_app(async {
            let service = self.file_service.read().await;
            service
                .complete_multipart(CompleteMultipartRequest {
                    file_id: request.file_id,
                    upload_id: request.upload_id,
                    bucket: request.bucket,
                    parts: request
                        .parts
                        .into_iter()
                        .map(|part| PartInfoDto {
                            part_number: part.part_number,
                            etag: part.etag,
                            size: part.size,
                        })
                        .collect(),
                })
                .await?;
            Ok(())
        })
    }

    /// Reads the requested inclusive range from the selected platform bucket.
    fn read_range(
        &self,
        actor: FileTransferActor,
        file_id: &str,
        bucket: &str,
        start: i64,
        end: i64,
    ) -> ProtocolResult<Vec<u8>> {
        block_on_app(async {
            let service = self.file_service.read().await;
            let mut range = service
                .download_file_range(actor.user_id, file_id, bucket, start, end)
                .await?;
            let mut data = Vec::new();
            range.stream.read_to_end(&mut data).await.map_err(|error| {
                AppError::with_message(ErrorCode::ServiceUnavailable, error.to_string())
            })?;
            Ok(data)
        })
    }
}

/// Registers the shared legacy file handlers under the platform RPC catalog owner.
pub fn register_upload_compat_handlers(
    registry: &mut MethodRegistry,
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
) {
    let host = Arc::new(UploadCompatDeps {
        file_service,
        connection_manager,
        user_repo,
    });
    for (metadata, handler) in legacy_upload_handlers(host) {
        registry.register(metadata, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        BucketConfig, BucketPolicy, FileSystemConfig, LocalStorageConfig, S3StorageConfig,
        StorageModeConfig, UploadLimitsConfig,
    };
    use crate::messaging::gateway::{
        audit::GatewayAuditLogger,
        rate_limiter::{RateLimitConfig, RateLimiter},
    };
    use crate::models::file::{
        generate_file_id, AttachmentEncryptType, FileContentType, UploadRequest,
    };
    use crate::repository::{
        FileEntity, FileFilter, FileRepository, NewFileEntity, PagedResult, Pagination,
        UpdateFileEntity, UploadStatus, UserEntity, UserFilter,
    };
    use crate::storage::{LocalStorageBackend, StorageBackend};
    use async_trait::async_trait;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD, Engine as _};
    use chrono::Utc;
    use im_protocol::protocol::{
        file_hash::Kind as FileHashKind, input_file_location::Kind as InputFileLocationKind,
        input_web_file_location::Kind as InputWebFileLocationKind,
        upload_cdn_file::Kind as UploadCdnFileKind, upload_file::Kind as UploadFileKind,
        upload_web_file::Kind as UploadWebFileKind, ApiMethodId, InputDocumentFileLocationCtor,
        InputFileLocation, InputWebFileLocation, InputWebFileLocationCtor,
        UploadGetCdnFileHashesRequest, UploadGetCdnFileHashesResponse, UploadGetCdnFileRequest,
        UploadGetCdnFileResponse, UploadGetFileRequest, UploadGetFileResponse,
        UploadGetWebFileRequest, UploadGetWebFileResponse, UploadReuploadCdnFileRequest,
        UploadReuploadCdnFileResponse, UploadSaveBigFilePartRequest, UploadSaveFilePartRequest,
    };
    use prost::Message;
    use std::collections::HashMap;
    use std::sync::RwLock as StdRwLock;
    use tempfile::TempDir;
    use uuid::Uuid;

    #[derive(Default)]
    struct StubUserRepo {
        by_id: StdRwLock<HashMap<i64, UserEntity>>,
    }

    impl StubUserRepo {
        fn insert(&self, user: UserEntity) {
            self.by_id
                .write()
                .expect("lock poisoned")
                .insert(user.id, user);
        }
    }

    #[async_trait]
    impl UserRepository for StubUserRepo {
        async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(self.by_id.read().expect("lock poisoned").get(&id).cloned())
        }

        async fn find_by_username_global(
            &self,
            username: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(self
                .by_id
                .read()
                .expect("lock poisoned")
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
                .by_id
                .read()
                .expect("lock poisoned")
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
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .find(|user| user.tenant_id == tenant_id && user.email == email)
                .cloned())
        }

        async fn create(
            &self,
            user: crate::repository::NewUserEntity,
        ) -> Result<UserEntity, RepositoryError> {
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
            update: crate::repository::UpdateUserEntity,
        ) -> Result<UserEntity, RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let user = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("user not found".to_string()))?;
            if let Some(email) = update.email {
                user.email = email;
            }
            if let Some(real_name) = update.real_name {
                user.real_name = Some(real_name);
            }
            if let Some(avatar) = update.avatar {
                user.avatar = Some(avatar);
            }
            if let Some(phone) = update.phone {
                user.phone = Some(phone);
            }
            if let Some(is_active) = update.is_active {
                user.is_active = is_active;
            }
            if let Some(password_hash) = update.password_hash {
                user.password_hash = password_hash;
            }
            user.updated_at = Utc::now();
            Ok(user.clone())
        }

        async fn update_username(
            &self,
            id: i64,
            username: &str,
        ) -> Result<UserEntity, RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let user = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("user not found".to_string()))?;
            user.username = username.to_string();
            user.updated_at = Utc::now();
            Ok(user.clone())
        }

        async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let user = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("user not found".to_string()))?;
            user.deleted_at = Some(Utc::now());
            Ok(())
        }

        async fn list(
            &self,
            filter: UserFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<UserEntity>, RepositoryError> {
            let mut users: Vec<UserEntity> = self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .filter(|user| {
                    if let Some(tenant_id) = filter.tenant_id {
                        if user.tenant_id != tenant_id {
                            return false;
                        }
                    }
                    if let Some(ref username) = filter.username {
                        if &user.username != username {
                            return false;
                        }
                    }
                    if let Some(ref email) = filter.email {
                        if &user.email != email {
                            return false;
                        }
                    }
                    if let Some(is_active) = filter.is_active {
                        if user.is_active != is_active {
                            return false;
                        }
                    }
                    if let Some(ref search) = filter.search {
                        if !user.username.contains(search) && !user.email.contains(search) {
                            return false;
                        }
                    }
                    true
                })
                .cloned()
                .collect();

            users.sort_by_key(|user| user.id);
            let total = users.len() as i64;
            let offset = pagination.offset() as usize;
            let page_size = pagination.page_size as usize;
            let items = if offset >= users.len() {
                Vec::new()
            } else {
                users.into_iter().skip(offset).take(page_size).collect()
            };
            Ok(PagedResult::new(items, total, &pagination))
        }

        async fn username_exists(
            &self,
            tenant_id: Uuid,
            username: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .any(|user| user.tenant_id == tenant_id && user.username == username))
        }

        async fn email_exists(
            &self,
            tenant_id: Uuid,
            email: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .any(|user| user.tenant_id == tenant_id && user.email == email))
        }
    }

    #[derive(Default)]
    struct StubFileRepo {
        by_id: StdRwLock<HashMap<Uuid, FileEntity>>,
        by_file_id: StdRwLock<HashMap<String, Uuid>>,
    }

    impl StubFileRepo {
        fn to_entity(file: NewFileEntity) -> FileEntity {
            let now = Utc::now();
            FileEntity {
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
                completed_at: None,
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
            }
        }
    }

    #[async_trait]
    impl FileRepository for StubFileRepo {
        async fn find_by_id(&self, id: Uuid) -> Result<Option<FileEntity>, RepositoryError> {
            Ok(self.by_id.read().expect("lock poisoned").get(&id).cloned())
        }

        async fn find_by_file_id(
            &self,
            file_id: &str,
        ) -> Result<Option<FileEntity>, RepositoryError> {
            let by_file_id = self.by_file_id.read().expect("lock poisoned");
            let by_id = self.by_id.read().expect("lock poisoned");
            Ok(by_file_id
                .get(file_id)
                .and_then(|id| by_id.get(id))
                .cloned())
        }

        async fn find_by_md5(
            &self,
            tenant_id: Uuid,
            bucket: &str,
            md5: &str,
        ) -> Result<Option<FileEntity>, RepositoryError> {
            Ok(self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .find(|file| {
                    file.tenant_id == tenant_id
                        && file.bucket == bucket
                        && file.md5_hash == md5
                        && file.deleted_at.is_none()
                })
                .cloned())
        }

        async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError> {
            let entity = Self::to_entity(file);
            self.by_file_id
                .write()
                .expect("lock poisoned")
                .insert(entity.file_id.clone(), entity.id);
            self.by_id
                .write()
                .expect("lock poisoned")
                .insert(entity.id, entity.clone());
            Ok(entity)
        }

        async fn update(
            &self,
            id: Uuid,
            update: UpdateFileEntity,
        ) -> Result<FileEntity, RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let file = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;
            if let Some(storage_path) = update.storage_path {
                file.storage_path = storage_path;
            }
            if let Some(uploaded_parts) = update.uploaded_parts {
                file.uploaded_parts = Some(uploaded_parts);
            }
            if let Some(status) = update.upload_status {
                file.upload_status = status;
            }
            file.completed_at = update.completed_at;
            file.deleted_at = update.deleted_at;
            file.updated_at = Utc::now();
            Ok(file.clone())
        }

        async fn update_uploaded_parts(&self, id: Uuid, count: i32) -> Result<(), RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let file = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;
            file.uploaded_parts = Some(count);
            file.updated_at = Utc::now();
            Ok(())
        }

        async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let file = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;
            file.deleted_at = Some(Utc::now());
            file.updated_at = Utc::now();
            Ok(())
        }

        async fn list(
            &self,
            filter: FileFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<FileEntity>, RepositoryError> {
            let mut items: Vec<FileEntity> = self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .filter(|file| {
                    if let Some(tenant_id) = filter.tenant_id {
                        if file.tenant_id != tenant_id {
                            return false;
                        }
                    }
                    if let Some(uploader_id) = filter.uploader_id {
                        if file.uploader_id != uploader_id {
                            return false;
                        }
                    }
                    if let Some(ref bucket) = filter.bucket {
                        if &file.bucket != bucket {
                            return false;
                        }
                    }
                    if let Some(ref upload_status) = filter.upload_status {
                        if file.upload_status.as_str() != upload_status {
                            return false;
                        }
                    }
                    file.deleted_at.is_none()
                })
                .cloned()
                .collect();
            items.sort_by_key(|file| file.created_at);
            let total = items.len() as i64;
            let offset = pagination.offset() as usize;
            let page_size = pagination.page_size as usize;
            let paged = if offset >= items.len() {
                Vec::new()
            } else {
                items.into_iter().skip(offset).take(page_size).collect()
            };
            Ok(PagedResult::new(paged, total, &pagination))
        }

        async fn list_by_uploader(
            &self,
            uploader_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<FileEntity>, RepositoryError> {
            let filter = FileFilter {
                uploader_id: Some(uploader_id),
                ..Default::default()
            };
            self.list(filter, pagination).await
        }
    }

    struct TestHarness {
        _temp_dir: TempDir,
        deps: Arc<UploadCompatDeps>,
        files: Arc<StubFileRepo>,
        registry: MethodRegistry,
    }

    impl TestHarness {
        /// Dispatches through the platform registration and authentication policies.
        fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
            self.registry
                .handle_request(context, context.method_id(), params)
        }
    }

    fn test_context(method_id: i32) -> RpcContext {
        test_context_for_user(method_id, 1001)
    }

    /// Creates a verified RPC context for a fixture tenant account.
    fn test_context_for_user(method_id: i32, user_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("upload-compat-test".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .app_id(Some(1))
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    async fn build_harness() -> TestHarness {
        let temp_dir = TempDir::new().expect("tempdir");
        let fs_config = FileSystemConfig {
            storage_mode: StorageModeConfig::Local,
            local: LocalStorageConfig {
                base_path: temp_dir.path().to_string_lossy().to_string(),
                buckets: vec![
                    BucketConfig {
                        name: "default".to_string(),
                        policy: BucketPolicy::Private,
                    },
                    BucketConfig {
                        name: "public".to_string(),
                        policy: BucketPolicy::Public,
                    },
                    BucketConfig {
                        name: "private".to_string(),
                        policy: BucketPolicy::Private,
                    },
                ],
            },
            s3: S3StorageConfig::default(),
            upload: UploadLimitsConfig {
                part_size: 4,
                multipart_threshold: 4,
                ..UploadLimitsConfig::default()
            },
        };

        let storage_backend: Arc<dyn StorageBackend> =
            Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
        storage_backend
            .init()
            .await
            .expect("local storage init should succeed");

        let files = Arc::new(StubFileRepo::default());
        let file_service = Arc::new(RwLock::new(FileService::new(
            storage_backend,
            fs_config,
            files.clone(),
            None,
        )));

        let user_repo = Arc::new(StubUserRepo::default());
        let uploader = UserEntity {
            id: 1001,
            tenant_id: TEST_TENANT,
            username: "upload_tester".to_string(),
            email: "upload_tester@example.com".to_string(),
            password_hash: "hash".to_string(),
            real_name: None,
            avatar: None,
            phone: None,
            is_active: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        };
        user_repo.insert(uploader.clone());
        user_repo.insert(UserEntity {
            id: 1002,
            username: "upload_recipient".into(),
            email: "upload_recipient@example.com".into(),
            ..uploader
        });

        let connection_manager = Arc::new(ConnectionManager::new());
        connection_manager.set_protocol_user_id(1001_i64, 1001_i64);
        connection_manager.set_protocol_user_id(1002_i64, 1002_i64);

        let deps = Arc::new(UploadCompatDeps {
            file_service,
            connection_manager,
            user_repo,
        });
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        register_upload_compat_handlers(
            &mut registry,
            deps.file_service.clone(),
            deps.connection_manager.clone(),
            deps.user_repo.clone(),
        );
        TestHarness {
            _temp_dir: temp_dir,
            deps,
            files,
            registry,
        }
    }

    /// Tenant of the fixture user 1001 (files are tenant-scoped since f2 task 6.15).
    const TEST_TENANT: Uuid = Uuid::from_u128(0x1001);

    async fn upload_fixture_file(harness: &TestHarness, payload: &[u8]) -> String {
        let service = harness.deps.file_service.read().await;
        let uploaded = service
            .upload_file(
                1001,
                TEST_TENANT,
                UploadRequest {
                    bucket: "public".to_string(),
                    filename: "fixture.bin".to_string(),
                    client_file_id: generate_file_id(
                        crate::services::file::file_id_namespace(),
                        1001,
                        AttachmentEncryptType::None,
                        FileContentType::Document,
                        "public",
                    ),
                    encrypt_type: AttachmentEncryptType::None,
                    content_type: Some(FileContentType::Document),
                    md5: None,
                    encryption_key: None,
                    media_metadata: None,
                    media_relation: None,
                },
                payload.to_vec(),
            )
            .await
            .expect("fixture upload should succeed");
        uploaded.file_id
    }

    /// Reads the sole fixture object and verifies its persisted upload status.
    fn fixture_object(harness: &TestHarness, status: UploadStatus) -> String {
        let files = harness.files.by_id.read().expect("file repository lock");
        assert_eq!(files.len(), 1);
        let file = files.values().next().expect("persisted fixture file");
        assert_eq!(file.upload_status, status);
        file.file_id.clone()
    }

    #[tokio::test]
    async fn upload_get_file_reads_input_document_location() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;

        let request = UploadGetFileRequest {
            precise: None,
            cdn_supported: None,
            location: Some(InputFileLocation {
                kind: Some(InputFileLocationKind::InputDocumentFileLocation(
                    InputDocumentFileLocationCtor {
                        id: file_id,
                        access_hash: String::new(),
                        file_reference: Vec::new(),
                        thumb_size: String::new(),
                    },
                )),
            }),
            offset: 1,
            limit: 3,
        };

        let response_bytes = harness
            .handle(
                &test_context(ApiMethodId::ApiUploadGetfile as i32),
                &request.encode_to_vec(),
            )
            .expect("upload.getFile should succeed");
        let response = UploadGetFileResponse::decode(response_bytes.as_slice())
            .expect("response should decode");
        let result = response.result.expect("response result should exist");
        match result.kind {
            Some(UploadFileKind::UploadFile(file)) => {
                assert_eq!(file.bytes, b"ell".to_vec());
            }
            _ => panic!("expected UploadFileCtor payload"),
        }
    }

    #[tokio::test]
    async fn upload_get_web_file_reads_supported_url() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;

        let request = UploadGetWebFileRequest {
            location: Some(InputWebFileLocation {
                kind: Some(InputWebFileLocationKind::InputWebFileLocation(
                    InputWebFileLocationCtor {
                        url: format!("/api/fs/download/{}", file_id),
                        access_hash: 0,
                    },
                )),
            }),
            offset: 0,
            limit: 5,
        };

        let response_bytes = harness
            .handle(
                &test_context(ApiMethodId::ApiUploadGetwebfile as i32),
                &request.encode_to_vec(),
            )
            .expect("upload.getWebFile should succeed");
        let response = UploadGetWebFileResponse::decode(response_bytes.as_slice())
            .expect("response should decode");
        let result = response.result.expect("response result should exist");
        match result.kind {
            Some(UploadWebFileKind::UploadWebFile(file)) => {
                assert_eq!(file.bytes, b"hello".to_vec());
            }
            _ => panic!("expected UploadWebFileCtor payload"),
        }
    }

    #[tokio::test]
    async fn save_big_file_part_completes_only_when_total_parts_reached() {
        let harness = build_harness().await;
        let context = test_context(ApiMethodId::ApiUploadSavebigfilepart as i32);

        let first = UploadSaveBigFilePartRequest {
            file_id: "client-big-file-id".to_string(),
            file_part: 0,
            file_total_parts: 2,
            bytes: b"ab".to_vec(),
        };
        harness
            .handle(&context, &first.encode_to_vec())
            .expect("first part should succeed");
        let pending_file_id = fixture_object(&harness, UploadStatus::Uploading);

        let second = UploadSaveBigFilePartRequest {
            file_id: "client-big-file-id".to_string(),
            file_part: 1,
            file_total_parts: 2,
            bytes: b"cd".to_vec(),
        };
        harness
            .handle(&context, &second.encode_to_vec())
            .expect("second part should succeed");

        let backend_file_id = fixture_object(&harness, UploadStatus::Completed);
        assert_eq!(backend_file_id, pending_file_id);

        let service = harness.deps.file_service.read().await;
        let payload = service
            .download_file(1001, &backend_file_id, "default")
            .await
            .expect("completed file should be downloadable");
        assert_eq!(payload, b"abcd".to_vec());
    }

    #[tokio::test]
    async fn save_file_part_completes_on_short_chunk() {
        let harness = build_harness().await;
        let context = test_context(ApiMethodId::ApiUploadSavefilepart as i32);

        let request = UploadSaveFilePartRequest {
            file_id: "client-short-file-id".to_string(),
            file_part: 0,
            bytes: b"xy".to_vec(),
        };

        harness
            .handle(&context, &request.encode_to_vec())
            .expect("saveFilePart should succeed");

        let backend_file_id = fixture_object(&harness, UploadStatus::Completed);

        let service = harness.deps.file_service.read().await;
        let payload = service
            .download_file(1001, &backend_file_id, "default")
            .await
            .expect("completed short upload should be downloadable");
        assert_eq!(payload, b"xy".to_vec());
        drop(service);

        let request = UploadGetFileRequest {
            location: Some(InputFileLocation {
                kind: Some(InputFileLocationKind::InputDocumentFileLocation(
                    InputDocumentFileLocationCtor {
                        id: "client-short-file-id".into(),
                        ..Default::default()
                    },
                )),
            }),
            limit: 2,
            ..Default::default()
        };
        let bytes = harness
            .handle(
                &test_context_for_user(ApiMethodId::ApiUploadGetfile as i32, 1002),
                &request.encode_to_vec(),
            )
            .expect("another account in the same tenant and app can read the completed alias");
        let response = UploadGetFileResponse::decode(bytes.as_slice()).unwrap();
        match response.result.unwrap().kind.unwrap() {
            UploadFileKind::UploadFile(file) => assert_eq!(file.bytes, b"xy"),
            _ => panic!("expected UploadFileCtor payload"),
        }
    }

    #[tokio::test]
    async fn upload_get_cdn_file_validates_and_returns_compat_payload() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;

        let bad = UploadGetCdnFileRequest {
            file_token: Vec::new(),
            offset: 0,
            limit: 0,
        };
        let bad_result = harness.handle(
            &test_context(ApiMethodId::ApiUploadGetcdnfile as i32),
            &bad.encode_to_vec(),
        );
        assert!(matches!(
            bad_result,
            Err(ProtocolError::RpcError { code: 400, .. })
        ));

        let good = UploadGetCdnFileRequest {
            file_token: file_id.into_bytes(),
            offset: 1,
            limit: 3,
        };
        let good_bytes = harness
            .handle(
                &test_context(ApiMethodId::ApiUploadGetcdnfile as i32),
                &good.encode_to_vec(),
            )
            .expect("upload.getCdnFile should succeed");
        let response = UploadGetCdnFileResponse::decode(good_bytes.as_slice())
            .expect("response should decode");
        let result = response.result.expect("response result should exist");
        match result.kind {
            Some(UploadCdnFileKind::UploadCdnFile(payload)) => {
                assert_eq!(payload.bytes, b"ell".to_vec());
            }
            _ => panic!("expected UploadCdnFileCtor payload"),
        }
    }

    #[tokio::test]
    async fn upload_reupload_cdn_file_validates_and_returns_empty_hashes() {
        let harness = build_harness().await;

        let bad = UploadReuploadCdnFileRequest {
            file_token: Vec::new(),
            request_token: Vec::new(),
        };
        let bad_result = harness.handle(
            &test_context(ApiMethodId::ApiUploadReuploadcdnfile as i32),
            &bad.encode_to_vec(),
        );
        assert!(matches!(
            bad_result,
            Err(ProtocolError::RpcError { code: 400, .. })
        ));

        let good = UploadReuploadCdnFileRequest {
            file_token: vec![1],
            request_token: vec![2],
        };
        let good_bytes = harness
            .handle(
                &test_context(ApiMethodId::ApiUploadReuploadcdnfile as i32),
                &good.encode_to_vec(),
            )
            .expect("upload.reuploadCdnFile should succeed");
        let response = UploadReuploadCdnFileResponse::decode(good_bytes.as_slice())
            .expect("response should decode");
        assert!(response.result.is_empty());
    }

    #[tokio::test]
    async fn upload_get_cdn_file_hashes_returns_digest_for_existing_file() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;

        let request = UploadGetCdnFileHashesRequest {
            file_token: file_id.into_bytes(),
            offset: 0,
        };

        let bytes = harness
            .handle(
                &test_context(ApiMethodId::ApiUploadGetcdnfilehashes as i32),
                &request.encode_to_vec(),
            )
            .expect("upload.getCdnFileHashes should succeed");
        let response = UploadGetCdnFileHashesResponse::decode(bytes.as_slice())
            .expect("response should decode");
        assert_eq!(response.result.len(), 1);
        match &response.result[0].kind {
            Some(FileHashKind::FileHash(hash)) => {
                assert_eq!(hash.offset, 0);
                assert_eq!(hash.limit, 5);
                assert_eq!(hash.hash.len(), 16);
            }
            _ => panic!("expected FileHashCtor payload"),
        }
    }

    #[tokio::test]
    async fn upload_get_cdn_file_accepts_base64url_token() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;

        let encoded = BASE64_URL_SAFE_NO_PAD.encode(file_id.as_bytes());
        let request = UploadGetCdnFileRequest {
            file_token: encoded.into_bytes(),
            offset: 0,
            limit: 5,
        };

        let bytes = harness
            .handle(
                &test_context(ApiMethodId::ApiUploadGetcdnfile as i32),
                &request.encode_to_vec(),
            )
            .expect("upload.getCdnFile should accept base64url file_token");
        let response =
            UploadGetCdnFileResponse::decode(bytes.as_slice()).expect("response should decode");
        let result = response.result.expect("response result should exist");
        match result.kind {
            Some(UploadCdnFileKind::UploadCdnFile(payload)) => {
                assert_eq!(payload.bytes, b"hello".to_vec());
            }
            _ => panic!("expected UploadCdnFileCtor payload"),
        }
    }

    #[tokio::test]
    async fn upload_get_cdn_file_hashes_accepts_base64url_token() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;

        let encoded = BASE64_URL_SAFE_NO_PAD.encode(file_id.as_bytes());
        let request = UploadGetCdnFileHashesRequest {
            file_token: encoded.into_bytes(),
            offset: 0,
        };

        let bytes = harness
            .handle(
                &test_context(ApiMethodId::ApiUploadGetcdnfilehashes as i32),
                &request.encode_to_vec(),
            )
            .expect("upload.getCdnFileHashes should accept base64url file_token");
        let response = UploadGetCdnFileHashesResponse::decode(bytes.as_slice())
            .expect("response should decode");
        assert_eq!(response.result.len(), 1);
        match &response.result[0].kind {
            Some(FileHashKind::FileHash(hash)) => {
                assert_eq!(hash.offset, 0);
                assert_eq!(hash.limit, 5);
            }
            _ => panic!("expected FileHashCtor payload"),
        }
    }
}
