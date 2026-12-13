//! 文件协议网关 RPC handlers
//!
//! 将 `API_FILE_*` 协议方法映射到 backend 现有 `FileService`。

use std::future::Future;
use std::sync::Arc;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    FileBucketInfo, FileBucketPolicyValue, FileCheckMd5Request, FileConfirmMultipartRequest,
    FileConfirmUploadRequest, FileContentTypeValue, FileEncryptTypeValue,
    FileMultipartAbortRequest, FileMultipartCompleteRequest, FileMultipartInitRequest,
    FileMultipartUploadPartRequest, FilePartInfo, FilePresignedDownloadRequest,
    FilePresignedDownloadResponse, FilePresignedMultipartInitRequest,
    FilePresignedMultipartInitResponse, FilePresignedMultipartRefreshRequest,
    FilePresignedMultipartRefreshResponse, FilePresignedPartUrl, FilePresignedUploadRequest,
    FilePresignedUploadResponse, FileStorageModeValue, FileUploadRequest,
};
use im_protocol::rpc_context::RpcContext;
use mp_im::protocol::file_access::{
    ConfirmedFile, FileAccessHost, FileCapabilities, FileDirectUploadHost, MatchingFile,
};
pub use mp_im::protocol::file_access::{
    FileCheckMd5Handler, FileConfirmMultipartHandler, FileConfirmUploadHandler,
    FileGetFsConfigHandler, FilePresignedDownloadHandler, FilePresignedMultipartInitHandler,
    FilePresignedMultipartRefreshHandler, FilePresignedUploadHandler,
};
use mp_im::protocol::file_gateway::file_handlers;
use mp_im::protocol::file_multipart::{
    CompletedMultipartUpload, MultipartUploadHost, MultipartUploadSession,
};
pub use mp_im::protocol::file_multipart::{
    FileMultipartAbortHandler, FileMultipartCompleteHandler, FileMultipartInitHandler,
    FileMultipartUploadPartHandler,
};
use mp_im::protocol::file_transfer::{
    DownloadedFile, DownloadedRange, FileTransferActor, FileTransferHost, FileTransferMedia,
    UploadedFile,
};
pub use mp_im::protocol::file_transfer::{FileDownloadHandler, FileUploadHandler};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::errors::AppError;
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::gateway::method_registry::MethodRegistry;
use crate::models::file::{
    AttachmentEncryptType, CompleteMultipartRequest, FileContentType, FileMediaMetadataDto,
    FileMediaRelationDto, FileMediaRole, FileVariantType, InitMultipartRequest, PartInfoDto,
    PresignedDownloadRequest, PresignedMultipartInitRequest, PresignedMultipartRefreshRequest,
    PresignedPartUrl, PresignedUploadRequest, UploadPartRequest, UploadRequest,
};
use crate::models::file::{ConfirmMultipartRequest, ConfirmUploadRequest};
use crate::repository::{RepositoryError, UserRepository};
use crate::services::file::FileService;

struct FileGatewayDeps {
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
}

fn map_app_error(err: AppError) -> ProtocolError {
    let code = err.code.http_status().as_u16() as i32;
    let message = err
        .message
        .unwrap_or_else(|| err.code.i18n_key().to_string());
    ProtocolError::RpcError { code, message }
}

fn map_repository_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

fn build_runtime() -> ProtocolResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))
}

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

fn require_protocol_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

fn resolve_user_identity(
    deps: &FileGatewayDeps,
    context: &RpcContext,
) -> ProtocolResult<(Uuid, i64)> {
    let protocol_user_id = require_protocol_user_id(context)?;
    let user_id = deps
        .connection_manager
        .get_user_id_by_protocol_id(protocol_user_id)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 404,
            message: "protocol user mapping not found".to_string(),
        })?;

    let user = block_on_repo(deps.user_repo.find_by_id(user_id))?.ok_or_else(|| {
        ProtocolError::RpcError {
            code: 404,
            message: "user not found".to_string(),
        }
    })?;

    Ok((user.tenant_id, user_id))
}

/// Maps the platform storage configuration to the shared file protocol enum.
pub(super) fn to_proto_storage_mode(value: &str) -> FileStorageModeValue {
    match value {
        "local" => FileStorageModeValue::FileStorageModeLocal,
        "proxy_s3" => FileStorageModeValue::FileStorageModeProxyS3,
        "direct_s3" => FileStorageModeValue::FileStorageModeDirectS3,
        _ => FileStorageModeValue::FileStorageModeUnspecified,
    }
}

fn to_proto_bucket_policy(value: &str) -> i32 {
    match value {
        "public" => FileBucketPolicyValue::FileBucketPolicyPublic as i32,
        "private" => FileBucketPolicyValue::FileBucketPolicyPrivate as i32,
        _ => FileBucketPolicyValue::FileBucketPolicyUnspecified as i32,
    }
}

fn from_proto_encrypt_type(value: Option<i32>) -> AttachmentEncryptType {
    match value {
        Some(v) if v == FileEncryptTypeValue::FileEncryptTypeAesCbc as i32 => {
            AttachmentEncryptType::AesCbc
        }
        Some(v) if v == FileEncryptTypeValue::FileEncryptTypeAesGcm as i32 => {
            AttachmentEncryptType::AesGcm
        }
        Some(v) if v == FileEncryptTypeValue::FileEncryptTypeChacha20 as i32 => {
            AttachmentEncryptType::ChaCha20
        }
        _ => AttachmentEncryptType::None,
    }
}

fn from_proto_content_type(value: Option<i32>) -> Option<FileContentType> {
    match value {
        Some(v) if v == FileContentTypeValue::FileContentTypeUnknown as i32 => {
            Some(FileContentType::Unknown)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeImage as i32 => {
            Some(FileContentType::Image)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeVideo as i32 => {
            Some(FileContentType::Video)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeAudio as i32 => {
            Some(FileContentType::Audio)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeDocument as i32 => {
            Some(FileContentType::Document)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeArchive as i32 => {
            Some(FileContentType::Archive)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeText as i32 => {
            Some(FileContentType::Text)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeGif as i32 => {
            Some(FileContentType::Gif)
        }
        Some(v) if v == FileContentTypeValue::FileContentTypeOther as i32 => {
            Some(FileContentType::Other)
        }
        _ => None,
    }
}

fn to_part_info_dto(parts: Vec<FilePartInfo>) -> Vec<PartInfoDto> {
    parts
        .into_iter()
        .map(|part| PartInfoDto {
            part_number: part.part_number,
            etag: part.etag,
            size: part.size,
        })
        .collect()
}

fn to_file_part_info(part: PartInfoDto) -> FilePartInfo {
    FilePartInfo {
        part_number: part.part_number,
        etag: part.etag,
        size: part.size,
    }
}

fn to_proto_media_role(role: FileMediaRole) -> i32 {
    match role {
        FileMediaRole::Unspecified => {
            im_protocol::protocol::FileMediaRoleValue::FileMediaRoleUnspecified as i32
        }
        FileMediaRole::Original => {
            im_protocol::protocol::FileMediaRoleValue::FileMediaRoleOriginal as i32
        }
        FileMediaRole::Cover => {
            im_protocol::protocol::FileMediaRoleValue::FileMediaRoleCover as i32
        }
        FileMediaRole::Thumbnail => {
            im_protocol::protocol::FileMediaRoleValue::FileMediaRoleThumbnail as i32
        }
        FileMediaRole::Preview => {
            im_protocol::protocol::FileMediaRoleValue::FileMediaRolePreview as i32
        }
    }
}

fn to_proto_variant_type(variant: FileVariantType) -> i32 {
    match variant {
        FileVariantType::Unspecified => {
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeUnspecified as i32
        }
        FileVariantType::Original => {
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeOriginal as i32
        }
        FileVariantType::VideoCover => {
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeVideoCover as i32
        }
        FileVariantType::ImageCrop => {
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeImageCrop as i32
        }
        FileVariantType::ImageCompress => {
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeImageCompress as i32
        }
        FileVariantType::WebmFirstFramePng => {
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeWebmFirstFramePng as i32
        }
        FileVariantType::WebmFrameSequence => {
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeWebmFrameSequence as i32
        }
    }
}

fn from_proto_media_role(value: i32) -> Option<FileMediaRole> {
    match value {
        v if v == im_protocol::protocol::FileMediaRoleValue::FileMediaRoleOriginal as i32 => {
            Some(FileMediaRole::Original)
        }
        v if v == im_protocol::protocol::FileMediaRoleValue::FileMediaRoleCover as i32 => {
            Some(FileMediaRole::Cover)
        }
        v if v == im_protocol::protocol::FileMediaRoleValue::FileMediaRoleThumbnail as i32 => {
            Some(FileMediaRole::Thumbnail)
        }
        v if v == im_protocol::protocol::FileMediaRoleValue::FileMediaRolePreview as i32 => {
            Some(FileMediaRole::Preview)
        }
        _ => None,
    }
}

fn from_proto_variant_type(value: i32) -> Option<FileVariantType> {
    match value {
        v if v == im_protocol::protocol::FileVariantTypeValue::FileVariantTypeOriginal as i32 => {
            Some(FileVariantType::Original)
        }
        v if v == im_protocol::protocol::FileVariantTypeValue::FileVariantTypeVideoCover as i32 => {
            Some(FileVariantType::VideoCover)
        }
        v if v == im_protocol::protocol::FileVariantTypeValue::FileVariantTypeImageCrop as i32 => {
            Some(FileVariantType::ImageCrop)
        }
        v if v
            == im_protocol::protocol::FileVariantTypeValue::FileVariantTypeImageCompress as i32 =>
        {
            Some(FileVariantType::ImageCompress)
        }
        v if v
            == im_protocol::protocol::FileVariantTypeValue::FileVariantTypeWebmFirstFramePng
                as i32 =>
        {
            Some(FileVariantType::WebmFirstFramePng)
        }
        v if v
            == im_protocol::protocol::FileVariantTypeValue::FileVariantTypeWebmFrameSequence
                as i32 =>
        {
            Some(FileVariantType::WebmFrameSequence)
        }
        _ => None,
    }
}

fn from_proto_media_metadata(
    metadata: Option<im_protocol::protocol::FileMediaMetadata>,
) -> Option<FileMediaMetadataDto> {
    metadata.map(|value| FileMediaMetadataDto {
        duration_ms: value.duration_ms,
        width: value.width,
        height: value.height,
        bitrate: value.bitrate,
        frame_rate: value.frame_rate,
        video_codec: value.video_codec,
        audio_codec: value.audio_codec,
        container: value.container,
        rotation_degrees: value.rotation_degrees,
    })
}

fn from_proto_media_relation(
    relation: Option<im_protocol::protocol::FileMediaRelation>,
) -> Option<FileMediaRelationDto> {
    relation.map(|value| FileMediaRelationDto {
        media_role: from_proto_media_role(value.media_role),
        relation_flags: Some(value.relation_flags),
        variant_type: from_proto_variant_type(value.variant_type),
        variant_param_hash: Some(value.variant_param_hash),
        source_uuid: if value.source_uuid.is_empty() {
            None
        } else {
            Some(value.source_uuid)
        },
        source_file_id: value.source_file_id,
        cover_file_id: value.cover_file_id,
        cover_params_json: value.cover_params_json,
    })
}

fn to_proto_media_metadata(
    metadata: Option<FileMediaMetadataDto>,
) -> Option<im_protocol::protocol::FileMediaMetadata> {
    metadata.map(|value| im_protocol::protocol::FileMediaMetadata {
        duration_ms: value.duration_ms,
        width: value.width,
        height: value.height,
        bitrate: value.bitrate,
        frame_rate: value.frame_rate,
        video_codec: value.video_codec,
        audio_codec: value.audio_codec,
        container: value.container,
        rotation_degrees: value.rotation_degrees,
    })
}

fn to_proto_media_relation(
    relation: Option<FileMediaRelationDto>,
) -> Option<im_protocol::protocol::FileMediaRelation> {
    relation.map(|value| im_protocol::protocol::FileMediaRelation {
        media_role: value
            .media_role
            .map(to_proto_media_role)
            .unwrap_or(im_protocol::protocol::FileMediaRoleValue::FileMediaRoleUnspecified as i32),
        relation_flags: value.relation_flags.unwrap_or_default(),
        variant_type: value.variant_type.map(to_proto_variant_type).unwrap_or(
            im_protocol::protocol::FileVariantTypeValue::FileVariantTypeUnspecified as i32,
        ),
        variant_param_hash: value.variant_param_hash.unwrap_or_default(),
        source_uuid: value.source_uuid.unwrap_or_default(),
        source_file_id: value.source_file_id,
        cover_file_id: value.cover_file_id,
        cover_params_json: value.cover_params_json,
    })
}

impl FileTransferHost for FileGatewayDeps {
    /// Maps the verified protocol user to the platform storage account and tenant.
    fn resolve_actor(&self, context: &RpcContext) -> ProtocolResult<FileTransferActor> {
        let (tenant_id, user_id) = resolve_user_identity(self, context)?;
        Ok(FileTransferActor { tenant_id, user_id })
    }

    /// Adapts an in-band upload to the platform file service and its storage policy.
    fn upload(
        &self,
        _context: &RpcContext,
        actor: FileTransferActor,
        request: FileUploadRequest,
    ) -> ProtocolResult<UploadedFile> {
        let upload = UploadRequest {
            bucket: request.bucket,
            filename: request.filename,
            client_file_id: request.client_file_id,
            encrypt_type: from_proto_encrypt_type(request.encrypt_type),
            content_type: from_proto_content_type(request.content_type),
            md5: request.md5,
            encryption_key: request.encryption_key,
            media_metadata: from_proto_media_metadata(request.media_metadata),
            media_relation: from_proto_media_relation(request.media_relation),
        };

        block_on_app(async {
            let service = self.file_service.read().await;
            if service.is_direct_s3_mode() {
                return Err(AppError::with_message(
                    crate::errors::ErrorCode::InvalidParams,
                    "direct_s3 mode requires API_FILE_PRESIGNED_UPLOAD",
                ));
            }
            let uploaded = service
                .upload_file(actor.user_id, actor.tenant_id, upload, request.data)
                .await?;
            let storage_mode = to_proto_storage_mode(&service.get_fs_config().storage_mode);
            let media = service.get_file_media_info(&uploaded.file_id).await?;
            Ok(UploadedFile {
                file_id: uploaded.file_id,
                storage_path: uploaded.storage_path,
                file_size: uploaded.file_size,
                md5: uploaded.md5,
                download_url: Some(uploaded.download_url),
                storage_mode,
                verified_mime_type: None,
                media: FileTransferMedia {
                    metadata: to_proto_media_metadata(media.media_metadata),
                    relation: to_proto_media_relation(media.media_relation),
                },
            })
        })
    }

    /// Reads files through the existing platform service and reports the actual range.
    fn download(
        &self,
        _context: &RpcContext,
        actor: FileTransferActor,
        file_id: &str,
        bucket: &str,
        range: Option<(i64, i64)>,
    ) -> ProtocolResult<DownloadedFile> {
        block_on_app(async {
            use tokio::io::AsyncReadExt;

            let service = self.file_service.read().await;
            let (data, range) = if let Some((start, end)) = range {
                let mut downloaded = service
                    .download_file_range(actor.user_id, file_id, bucket, start, end)
                    .await?;
                let mut data = Vec::new();
                downloaded
                    .stream
                    .read_to_end(&mut data)
                    .await
                    .map_err(|e| {
                        AppError::with_message(
                            crate::errors::ErrorCode::ServiceUnavailable,
                            e.to_string(),
                        )
                    })?;
                let range = DownloadedRange {
                    start: downloaded.start,
                    end: downloaded.end,
                    total_size: downloaded.total_size,
                };
                (data, Some(range))
            } else {
                (
                    service
                        .download_file(actor.user_id, file_id, bucket)
                        .await?,
                    None,
                )
            };

            let media = service.get_file_media_info(file_id).await?;
            Ok(DownloadedFile {
                data,
                range,
                content_type: None,
                media: FileTransferMedia {
                    metadata: to_proto_media_metadata(media.media_metadata),
                    relation: to_proto_media_relation(media.media_relation),
                },
            })
        })
    }
}

impl MultipartUploadHost for FileGatewayDeps {
    /// Resolves the original uploader and starts the platform file session.
    fn initialize(
        &self,
        context: &RpcContext,
        request: FileMultipartInitRequest,
    ) -> ProtocolResult<MultipartUploadSession> {
        let (tenant_id, user_id) = resolve_user_identity(self, context)?;
        let init = InitMultipartRequest {
            bucket: request.bucket,
            filename: request.filename,
            client_file_id: request.client_file_id,
            size: request.size,
            encrypt_type: from_proto_encrypt_type(request.encrypt_type),
            md5: request.md5,
            encryption_key: request.encryption_key,
            media_metadata: from_proto_media_metadata(request.media_metadata),
            media_relation: from_proto_media_relation(request.media_relation),
        };

        block_on_app(async {
            let service = self.file_service.read().await;
            let session = service.init_multipart(user_id, tenant_id, init).await?;
            let storage_mode = to_proto_storage_mode(&service.get_fs_config().storage_mode);
            let media = service.get_file_media_info(&session.file_id).await?;
            Ok(MultipartUploadSession {
                file_id: session.file_id,
                upload_id: session.upload_id,
                part_size: session.part_size,
                total_parts: session.total_parts,
                storage_mode,
                media_relation: to_proto_media_relation(media.media_relation),
            })
        })
    }

    /// Hands the existing upload session and part contents to the file service.
    fn upload_part(
        &self,
        _context: &RpcContext,
        request: FileMultipartUploadPartRequest,
    ) -> ProtocolResult<FilePartInfo> {
        let upload = UploadPartRequest {
            file_id: request.file_id,
            upload_id: request.upload_id,
            part_number: request.part_number,
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let part = service.upload_part(upload, request.part_data).await?;
            Ok(to_file_part_info(part))
        })
    }

    /// Commits parts using the existing file service and returns the stored path.
    fn complete(
        &self,
        _context: &RpcContext,
        request: FileMultipartCompleteRequest,
    ) -> ProtocolResult<CompletedMultipartUpload> {
        let complete = CompleteMultipartRequest {
            file_id: request.file_id,
            upload_id: request.upload_id,
            bucket: request.bucket,
            parts: to_part_info_dto(request.parts),
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service.complete_multipart(complete).await?;
            Ok(CompletedMultipartUpload {
                file_id: result.file_id,
                storage_path: result.storage_path,
                storage_mode: to_proto_storage_mode(&service.get_fs_config().storage_mode),
                verified_mime_type: None,
            })
        })
    }

    /// Cancels the existing upload through its recorded storage location.
    fn abort(
        &self,
        _context: &RpcContext,
        request: FileMultipartAbortRequest,
    ) -> ProtocolResult<()> {
        block_on_app(async {
            let service = self.file_service.read().await;
            service
                .abort_multipart(&request.file_id, &request.upload_id)
                .await
        })
    }
}

impl FileDirectUploadHost for FileGatewayDeps {
    /// Selects whether the platform supports stored file metadata.
    fn supports_persisted_files(&self) -> bool {
        cfg!(feature = "database")
    }

    /// Reserves a single object and asks the configured storage for a signed PUT.
    fn presign_upload(
        &self,
        context: &RpcContext,
        request: FilePresignedUploadRequest,
    ) -> ProtocolResult<FilePresignedUploadResponse> {
        let (tenant_id, user_id) = resolve_user_identity(self, context)?;
        let upload = PresignedUploadRequest {
            bucket: request.bucket,
            filename: request.filename,
            client_file_id: request.client_file_id,
            size: request.size,
            md5: request.md5,
            encrypt_type: from_proto_encrypt_type(request.encrypt_type),
            encryption_key: request.encryption_key,
            expires_in: request.expires_in,
            media_metadata: from_proto_media_metadata(request.media_metadata),
            media_relation: from_proto_media_relation(request.media_relation),
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service
                .get_presigned_upload_url(user_id, tenant_id, upload)
                .await?;
            Ok(FilePresignedUploadResponse {
                file_id: result.file_id,
                upload_url: result.upload_url,
                expires_at: result.expires_at,
                method: result.method,
                ..Default::default()
            })
        })
    }

    /// Confirms that the object reached platform storage and returns its path.
    fn confirm_upload(
        &self,
        _context: &RpcContext,
        request: FileConfirmUploadRequest,
    ) -> ProtocolResult<ConfirmedFile> {
        let confirm = ConfirmUploadRequest {
            bucket: request.bucket,
            file_id: request.file_id,
            etag: request.etag,
            media_metadata: from_proto_media_metadata(request.media_metadata),
            media_relation: from_proto_media_relation(request.media_relation),
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service.confirm_upload(confirm).await?;
            Ok(ConfirmedFile {
                file_id: result.file_id,
                storage_path: result.storage_path,
                verified_mime_type: None,
            })
        })
    }
}

impl FileAccessHost for FileGatewayDeps {
    /// Adapts the platform's configured storage and visible bucket policies.
    fn file_capabilities(&self, _context: &RpcContext) -> ProtocolResult<FileCapabilities> {
        block_on_app(async {
            let service = self.file_service.read().await;
            let cfg = service.get_fs_config();
            Ok(FileCapabilities {
                storage_mode: to_proto_storage_mode(&cfg.storage_mode),
                max_file_size: cfg.max_file_size,
                allowed_mime_types: cfg.allowed_mime_types,
                multipart_threshold: cfg.multipart_threshold,
                buckets: cfg
                    .buckets
                    .into_iter()
                    .map(|bucket| FileBucketInfo {
                        name: bucket.name,
                        policy: to_proto_bucket_policy(&bucket.policy),
                    })
                    .collect(),
            })
        })
    }

    /// Searches within the tenant of the authenticated file account.
    fn check_md5(
        &self,
        context: &RpcContext,
        request: FileCheckMd5Request,
    ) -> ProtocolResult<Option<MatchingFile>> {
        let (tenant_id, _) = resolve_user_identity(self, context)?;
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service
                .check_by_md5(tenant_id, &request.bucket, &request.md5)
                .await?;
            Ok(result.map(|(file_id, encryption_key)| MatchingFile {
                file_id,
                encryption_key,
            }))
        })
    }

    /// Signs an existing object's download through the platform file policy.
    fn presign_download(
        &self,
        _context: &RpcContext,
        request: FilePresignedDownloadRequest,
    ) -> ProtocolResult<FilePresignedDownloadResponse> {
        let download = PresignedDownloadRequest {
            bucket: request.bucket,
            file_id: request.file_id,
            expires_in: request.expires_in,
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service.get_presigned_download_url(download).await?;
            Ok(FilePresignedDownloadResponse {
                file_id: result.file_id,
                download_url: result.download_url,
                expires_at: result.expires_at,
                method: result.method,
                direct_url: result.direct_url,
            })
        })
    }
}

impl mp_im::protocol::file_access::FileDirectMultipartUploadHost for FileGatewayDeps {
    /// Initializes a signed multipart upload for the authenticated tenant and user.
    fn presign_multipart_init(
        &self,
        context: &RpcContext,
        request: FilePresignedMultipartInitRequest,
    ) -> ProtocolResult<FilePresignedMultipartInitResponse> {
        let (tenant_id, user_id) = resolve_user_identity(self, context)?;
        let upload = PresignedMultipartInitRequest {
            bucket: request.bucket,
            filename: request.filename,
            client_file_id: request.client_file_id,
            size: request.size,
            md5: request.md5,
            encrypt_type: from_proto_encrypt_type(request.encrypt_type),
            encryption_key: request.encryption_key,
            expires_in: request.expires_in,
            media_metadata: from_proto_media_metadata(request.media_metadata),
            media_relation: from_proto_media_relation(request.media_relation),
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service
                .init_presigned_multipart(user_id, tenant_id, upload)
                .await?;
            Ok(FilePresignedMultipartInitResponse {
                file_id: result.file_id,
                upload_id: result.upload_id,
                part_size: result.part_size,
                total_parts: result.total_parts,
                part_urls: to_wire_signed_parts(result.part_urls),
            })
        })
    }

    /// Reissues signed part URLs through the configured multipart backend.
    fn presign_multipart_refresh(
        &self,
        _context: &RpcContext,
        request: FilePresignedMultipartRefreshRequest,
    ) -> ProtocolResult<FilePresignedMultipartRefreshResponse> {
        let refresh = PresignedMultipartRefreshRequest {
            bucket: request.bucket,
            file_id: request.file_id,
            upload_id: request.upload_id,
            part_numbers: request.part_numbers,
            expires_in: request.expires_in,
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service.refresh_presigned_multipart_urls(refresh).await?;
            Ok(FilePresignedMultipartRefreshResponse {
                file_id: result.file_id,
                upload_id: result.upload_id,
                part_urls: to_wire_signed_parts(result.part_urls),
            })
        })
    }

    /// Commits directly uploaded parts through the platform file service.
    fn confirm_multipart(
        &self,
        _context: &RpcContext,
        request: FileConfirmMultipartRequest,
    ) -> ProtocolResult<ConfirmedFile> {
        let confirm = ConfirmMultipartRequest {
            bucket: request.bucket,
            file_id: request.file_id,
            upload_id: request.upload_id,
            parts: to_part_info_dto(request.parts),
            media_metadata: from_proto_media_metadata(request.media_metadata),
            media_relation: from_proto_media_relation(request.media_relation),
        };
        block_on_app(async {
            let service = self.file_service.read().await;
            let result = service.confirm_multipart(confirm).await?;
            Ok(ConfirmedFile {
                file_id: result.file_id,
                storage_path: result.storage_path,
                verified_mime_type: None,
            })
        })
    }
}

/// Converts storage-generated URLs to their Wire2 representation.
fn to_wire_signed_parts(parts: Vec<PresignedPartUrl>) -> Vec<FilePresignedPartUrl> {
    parts
        .into_iter()
        .map(|part| FilePresignedPartUrl {
            part_number: part.part_number,
            upload_url: part.upload_url,
            expires_at: part.expires_at,
        })
        .collect()
}

/// Binds the shared file methods to the platform's storage and catalog.
pub fn register_file_handlers(
    registry: &mut MethodRegistry,
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
) {
    let storage = Arc::new(FileGatewayDeps {
        file_service,
        connection_manager,
        user_repo,
    });
    for (meta, handler) in file_handlers(storage.clone(), storage.clone(), storage) {
        registry.register(meta, handler);
    }
}
