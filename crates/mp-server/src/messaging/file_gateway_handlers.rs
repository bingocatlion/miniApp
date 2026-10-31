//! 文件协议网关 RPC handlers
//!
//! 将 `API_FILE_*` 协议方法映射到 backend 现有 `FileService`。

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, FileBucketInfo, FileBucketPolicyValue, FileCheckMd5Response, FileContentTypeValue,
    FileDownloadRequest, FileDownloadResponse, FileEncryptTypeValue, FileGetFsConfigRequest,
    FileGetFsConfigResponse, FileIdFormatValue, FileIdMeta, FileMultipartAbortRequest,
    FileMultipartAbortResponse, FileMultipartCompleteRequest, FileMultipartCompleteResponse,
    FileMultipartInitRequest, FileMultipartInitResponse, FileMultipartUploadPartRequest,
    FileMultipartUploadPartResponse, FilePartInfo, FilePresignedDownloadRequest,
    FilePresignedDownloadResponse, FilePresignedMultipartInitRequest,
    FilePresignedMultipartInitResponse, FilePresignedMultipartRefreshRequest,
    FilePresignedMultipartRefreshResponse, FilePresignedPartUrl, FilePresignedUploadRequest,
    FilePresignedUploadResponse, FileStorageModeValue, FileUploadRequest, FileUploadResponse,
};
#[cfg(feature = "database")]
use im_protocol::protocol::{
    FileCheckMd5Request, FileConfirmMultipartRequest, FileConfirmMultipartResponse,
    FileConfirmUploadRequest, FileConfirmUploadResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::errors::AppError;
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::models::file::{
    parse_file_id_meta, AttachmentEncryptType, CompleteMultipartRequest, FileContentType,
    FileIdFormat, FileMediaMetadataDto, FileMediaRelationDto, FileMediaRole, FileVariantType,
    InitMultipartRequest, PartInfoDto, PresignedDownloadRequest, PresignedMultipartInitRequest,
    PresignedMultipartRefreshRequest, PresignedUploadRequest, UploadPartRequest, UploadRequest,
};
#[cfg(feature = "database")]
use crate::models::file::{ConfirmMultipartRequest, ConfirmUploadRequest};
use crate::repository::{RepositoryError, UserRepository};
use crate::services::billing_checker::{
    quota_error_to_protocol_error, BillingChecker, BillingResult, NoOpBillingChecker, QuotaError,
};
use crate::services::file::FileService;

#[derive(Clone)]
struct FileGatewayDeps {
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
    billing_checker: Arc<dyn BillingChecker>,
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

fn block_on_billing<F>(future: F) -> Result<(), QuotaError>
where
    F: Future<Output = BillingResult<()>> + Send,
{
    let run = || {
        let runtime = build_runtime().map_err(|err| {
            QuotaError::new(
                crate::services::billing_checker::QuotaErrorCode::Internal,
                err.to_string(),
            )
        })?;
        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(QuotaError::new(
                crate::services::billing_checker::QuotaErrorCode::Internal,
                "billing runtime bridge thread panicked",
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

fn decode_params<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

fn normalized_context_app_id(context: &RpcContext) -> i64 {
    context
        .app_id()
        .filter(|value| *value > 0)
        .unwrap_or_else(crate::config::get_default_app_id)
}

fn to_proto_storage_mode(value: &str) -> i32 {
    match value {
        "local" => FileStorageModeValue::FileStorageModeLocal as i32,
        "proxy_s3" => FileStorageModeValue::FileStorageModeProxyS3 as i32,
        "direct_s3" => FileStorageModeValue::FileStorageModeDirectS3 as i32,
        _ => FileStorageModeValue::FileStorageModeUnspecified as i32,
    }
}

fn to_proto_bucket_policy(value: &str) -> i32 {
    match value {
        "public" => FileBucketPolicyValue::FileBucketPolicyPublic as i32,
        "private" => FileBucketPolicyValue::FileBucketPolicyPrivate as i32,
        _ => FileBucketPolicyValue::FileBucketPolicyUnspecified as i32,
    }
}

fn to_proto_encrypt_type(value: AttachmentEncryptType) -> i32 {
    match value {
        AttachmentEncryptType::None => FileEncryptTypeValue::FileEncryptTypeNone as i32,
        AttachmentEncryptType::AesCbc => FileEncryptTypeValue::FileEncryptTypeAesCbc as i32,
        AttachmentEncryptType::AesGcm => FileEncryptTypeValue::FileEncryptTypeAesGcm as i32,
        AttachmentEncryptType::ChaCha20 => FileEncryptTypeValue::FileEncryptTypeChacha20 as i32,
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

fn to_proto_content_type(value: FileContentType) -> i32 {
    match value {
        FileContentType::Unknown => FileContentTypeValue::FileContentTypeUnknown as i32,
        FileContentType::Image => FileContentTypeValue::FileContentTypeImage as i32,
        FileContentType::Video => FileContentTypeValue::FileContentTypeVideo as i32,
        FileContentType::Audio => FileContentTypeValue::FileContentTypeAudio as i32,
        FileContentType::Document => FileContentTypeValue::FileContentTypeDocument as i32,
        FileContentType::Archive => FileContentTypeValue::FileContentTypeArchive as i32,
        FileContentType::Text => FileContentTypeValue::FileContentTypeText as i32,
        FileContentType::Gif => FileContentTypeValue::FileContentTypeGif as i32,
        FileContentType::Other => FileContentTypeValue::FileContentTypeOther as i32,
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

fn i64_saturating_from_u64(value: u64) -> i64 {
    if value > i64::MAX as u64 {
        i64::MAX
    } else {
        value as i64
    }
}

fn file_id_format(file_id: &str) -> i32 {
    parse_file_id_meta(file_id)
        .map(|meta| match meta.format {
            FileIdFormat::LegacyV1Underscore => {
                FileIdFormatValue::FileIdFormatLegacyV1Underscore as i32
            }
            FileIdFormat::SdkV3Base64Url40bAppId => {
                FileIdFormatValue::FileIdFormatSdkV3Base64url40bAppid as i32
            }
            FileIdFormat::SdkV4Base64Url48bAppIdBucket => {
                FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket as i32
            }
            FileIdFormat::SdkV5Media => FileIdFormatValue::FileIdFormatSdkV5Base64urlMedia as i32,
        })
        .unwrap_or(FileIdFormatValue::FileIdFormatUnspecified as i32)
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

fn build_file_id_meta(file_id: &str) -> Option<FileIdMeta> {
    let meta = parse_file_id_meta(file_id)?;
    Some(FileIdMeta {
        file_id: file_id.to_string(),
        format: file_id_format(file_id),
        timestamp: Some(meta.timestamp),
        user_hash_hex: Some(meta.user_hash_hex),
        encrypt_type: Some(to_proto_encrypt_type(meta.encrypt_type)),
        content_type: Some(to_proto_content_type(meta.content_type)),
        file_uuid_hex: Some(meta.file_uuid_hex),
        media_role: meta.media_role.map(to_proto_media_role),
        relation_flags: meta.relation_flags,
        variant_type: meta.variant_type.map(to_proto_variant_type),
        variant_param_hash: meta.variant_param_hash,
        source_uuid: meta.source_uuid,
    })
}

pub struct FileGetFsConfigHandler {
    deps: FileGatewayDeps,
}

impl FileGetFsConfigHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileGetFsConfigHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = decode_params::<FileGetFsConfigRequest>(params)?;
        let cfg = {
            let runtime = build_runtime()?;
            runtime.block_on(async {
                let service = self.deps.file_service.read().await;
                service.get_fs_config()
            })
        };

        let buckets = cfg
            .buckets
            .into_iter()
            .map(|bucket| FileBucketInfo {
                name: bucket.name,
                policy: to_proto_bucket_policy(&bucket.policy),
            })
            .collect();

        Ok(FileGetFsConfigResponse {
            storage_mode: to_proto_storage_mode(&cfg.storage_mode),
            max_file_size: cfg.max_file_size,
            allowed_mime_types: cfg.allowed_mime_types,
            multipart_threshold: cfg.multipart_threshold,
            buckets,
            file_id_format: FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket as i32,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileGetFsConfig as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct FileCheckMd5Handler {
    deps: FileGatewayDeps,
}

impl FileCheckMd5Handler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileCheckMd5Handler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        #[cfg(not(feature = "database"))]
        {
            let _ = params;
            let _ = &self.deps;
            return Ok(FileCheckMd5Response {
                exists: false,
                file_id: None,
                encryption_key: None,
            }
            .encode_to_vec());
        }

        #[cfg(feature = "database")]
        {
            let req = decode_params::<FileCheckMd5Request>(params)?;
            // Files are tenant-scoped (f2 task 6.15).
            let (tenant_id, _user_id) = resolve_user_identity(&self.deps, context)?;
            let result = block_on_app(async {
                let service = self.deps.file_service.read().await;
                service.check_by_md5(tenant_id, &req.bucket, &req.md5).await
            })?;

            let (exists, file_id, encryption_key) = match result {
                Some((file_id, encryption_key)) => (true, Some(file_id), encryption_key),
                None => (false, None, None),
            };

            Ok(FileCheckMd5Response {
                exists,
                file_id,
                encryption_key,
            }
            .encode_to_vec())
        }
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileCheckMd5 as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct FileUploadHandler {
    deps: FileGatewayDeps,
}

impl FileUploadHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileUploadHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FileUploadRequest>(params)?;
        let media_metadata = from_proto_media_metadata(req.media_metadata);
        let media_relation = from_proto_media_relation(req.media_relation);
        let app_id = normalized_context_app_id(context);
        if let Err(quota_error) = block_on_billing(
            self.deps
                .billing_checker
                .check_upload_quota(app_id, req.data.len() as u64),
        ) {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("file_upload");
            tracing::warn!(
                app_id,
                error_code = ?denied.code,
                error_message = %denied.message,
                "billing denied file.upload"
            );
            return Err(quota_error_to_protocol_error(denied));
        }
        let (tenant_id, user_id) = resolve_user_identity(&self.deps, context)?;

        let upload_req = UploadRequest {
            bucket: req.bucket,
            filename: req.filename,
            client_file_id: req.client_file_id,
            encrypt_type: from_proto_encrypt_type(req.encrypt_type),
            content_type: from_proto_content_type(req.content_type),
            md5: req.md5,
            encryption_key: req.encryption_key,
            media_metadata,
            media_relation,
        };

        let (result, storage_mode_str, stored_media_metadata, stored_media_relation) =
            block_on_app(async {
                let service = self.deps.file_service.read().await;
                if service.is_direct_s3_mode() {
                    return Err(AppError::with_message(
                        crate::errors::ErrorCode::InvalidParams,
                        "direct_s3 mode requires API_FILE_PRESIGNED_UPLOAD",
                    ));
                }
                let uploaded = service
                    .upload_file(user_id, tenant_id, upload_req, req.data)
                    .await?;
                let storage_mode = service.get_fs_config().storage_mode;
                let media_info = service.get_file_media_info(&uploaded.file_id).await?;
                Ok((
                    uploaded,
                    storage_mode,
                    media_info.media_metadata,
                    media_info.media_relation,
                ))
            })?;

        Ok(FileUploadResponse {
            file_id: result.file_id.clone(),
            storage_path: result.storage_path,
            file_size: result.file_size,
            md5: result.md5,
            download_url: Some(result.download_url),
            storage_mode: to_proto_storage_mode(&storage_mode_str),
            file_id_meta: build_file_id_meta(&result.file_id),
            media_metadata: to_proto_media_metadata(stored_media_metadata),
            media_relation: to_proto_media_relation(stored_media_relation),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileUpload as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FileDownloadHandler {
    deps: FileGatewayDeps,
}

impl FileDownloadHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileDownloadHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FileDownloadRequest>(params)?;
        let (_tenant_id, user_id) = resolve_user_identity(&self.deps, context)?;
        let bucket = req.bucket.unwrap_or_else(|| "public".to_string());

        if req.range_start.is_some() ^ req.range_end.is_some() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "range_start and range_end must be both set".to_string(),
            });
        }

        if let (Some(start), Some(end)) = (req.range_start, req.range_end) {
            let response = block_on_app(async {
                use tokio::io::AsyncReadExt;

                let service = self.deps.file_service.read().await;
                let mut range = service
                    .download_file_range(user_id, &req.file_id, &bucket, start, end)
                    .await?;
                let mut data = Vec::new();
                range.stream.read_to_end(&mut data).await.map_err(|e| {
                    AppError::with_message(
                        crate::errors::ErrorCode::ServiceUnavailable,
                        e.to_string(),
                    )
                })?;
                let media_info = service.get_file_media_info(&req.file_id).await?;
                Ok(FileDownloadResponse {
                    data,
                    content_type: None,
                    is_partial: true,
                    range_start: Some(i64_saturating_from_u64(range.start)),
                    range_end: Some(i64_saturating_from_u64(range.end)),
                    total_size: Some(i64_saturating_from_u64(range.total_size)),
                    media_metadata: to_proto_media_metadata(media_info.media_metadata),
                    media_relation: to_proto_media_relation(media_info.media_relation),
                })
            })?;

            return Ok(response.encode_to_vec());
        }

        let (data, media_info) = block_on_app(async {
            let service = self.deps.file_service.read().await;
            let data = service
                .download_file(user_id, &req.file_id, &bucket)
                .await?;
            let media_info = service.get_file_media_info(&req.file_id).await?;
            Ok((data, media_info))
        })?;

        Ok(FileDownloadResponse {
            data,
            content_type: None,
            is_partial: false,
            range_start: None,
            range_end: None,
            total_size: None,
            media_metadata: to_proto_media_metadata(media_info.media_metadata),
            media_relation: to_proto_media_relation(media_info.media_relation),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileDownload as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FileMultipartInitHandler {
    deps: FileGatewayDeps,
}

impl FileMultipartInitHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileMultipartInitHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FileMultipartInitRequest>(params)?;
        let media_metadata = from_proto_media_metadata(req.media_metadata);
        let media_relation = from_proto_media_relation(req.media_relation);
        let app_id = normalized_context_app_id(context);
        if let Err(quota_error) = block_on_billing(
            self.deps
                .billing_checker
                .check_upload_quota(app_id, req.size.max(0) as u64),
        ) {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("file_multipart_init");
            tracing::warn!(
                app_id,
                error_code = ?denied.code,
                error_message = %denied.message,
                "billing denied file.multipartInit"
            );
            return Err(quota_error_to_protocol_error(denied));
        }
        let (tenant_id, user_id) = resolve_user_identity(&self.deps, context)?;
        let init_req = InitMultipartRequest {
            bucket: req.bucket,
            filename: req.filename,
            client_file_id: req.client_file_id,
            size: req.size,
            encrypt_type: from_proto_encrypt_type(req.encrypt_type),
            md5: req.md5,
            encryption_key: req.encryption_key,
            media_metadata,
            media_relation,
        };

        let (result, storage_mode, stored_media_relation) = block_on_app(async {
            let service = self.deps.file_service.read().await;
            let init = service.init_multipart(user_id, tenant_id, init_req).await?;
            let storage_mode = service.get_fs_config().storage_mode;
            let media_info = service.get_file_media_info(&init.file_id).await?;
            Ok((init, storage_mode, media_info.media_relation))
        })?;

        Ok(FileMultipartInitResponse {
            file_id: result.file_id,
            upload_id: result.upload_id,
            part_size: result.part_size,
            total_parts: result.total_parts,
            storage_mode: to_proto_storage_mode(&storage_mode),
            media_relation: to_proto_media_relation(stored_media_relation),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartInit as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FileMultipartUploadPartHandler {
    deps: FileGatewayDeps,
}

impl FileMultipartUploadPartHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileMultipartUploadPartHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FileMultipartUploadPartRequest>(params)?;
        let upload_req = UploadPartRequest {
            file_id: req.file_id,
            upload_id: req.upload_id,
            part_number: req.part_number,
        };

        let part = block_on_app(async {
            let service = self.deps.file_service.read().await;
            service.upload_part(upload_req, req.part_data).await
        })?;

        Ok(FileMultipartUploadPartResponse {
            part: Some(to_file_part_info(part)),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartUploadPart as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FileMultipartCompleteHandler {
    deps: FileGatewayDeps,
}

impl FileMultipartCompleteHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileMultipartCompleteHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FileMultipartCompleteRequest>(params)?;
        let complete_req = CompleteMultipartRequest {
            file_id: req.file_id,
            upload_id: req.upload_id,
            bucket: req.bucket,
            parts: to_part_info_dto(req.parts),
        };

        let (result, storage_mode) = block_on_app(async {
            let service = self.deps.file_service.read().await;
            let completed = service.complete_multipart(complete_req).await?;
            let storage_mode = service.get_fs_config().storage_mode;
            Ok((completed, storage_mode))
        })?;

        Ok(FileMultipartCompleteResponse {
            file_id: result.file_id,
            storage_path: result.storage_path,
            storage_mode: to_proto_storage_mode(&storage_mode),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartComplete as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FileMultipartAbortHandler {
    deps: FileGatewayDeps,
}

impl FileMultipartAbortHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileMultipartAbortHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FileMultipartAbortRequest>(params)?;
        block_on_app(async {
            let service = self.deps.file_service.read().await;
            service.abort_multipart(&req.file_id, &req.upload_id).await
        })?;

        Ok(FileMultipartAbortResponse { success: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartAbort as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FilePresignedUploadHandler {
    deps: FileGatewayDeps,
}

impl FilePresignedUploadHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FilePresignedUploadHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FilePresignedUploadRequest>(params)?;
        let media_metadata = from_proto_media_metadata(req.media_metadata);
        let media_relation = from_proto_media_relation(req.media_relation);
        let app_id = normalized_context_app_id(context);
        if let Err(quota_error) = block_on_billing(
            self.deps
                .billing_checker
                .check_upload_quota(app_id, req.size.max(0) as u64),
        ) {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("file_presigned_upload");
            tracing::warn!(
                app_id,
                error_code = ?denied.code,
                error_message = %denied.message,
                "billing denied file.presignedUpload"
            );
            return Err(quota_error_to_protocol_error(denied));
        }
        let (tenant_id, user_id) = resolve_user_identity(&self.deps, context)?;
        let service_req = PresignedUploadRequest {
            bucket: req.bucket,
            filename: req.filename,
            client_file_id: req.client_file_id,
            size: req.size,
            md5: req.md5,
            encrypt_type: from_proto_encrypt_type(req.encrypt_type),
            encryption_key: req.encryption_key,
            expires_in: req.expires_in,
            media_metadata,
            media_relation,
        };

        let result = block_on_app(async {
            let service = self.deps.file_service.read().await;
            service
                .get_presigned_upload_url(user_id, tenant_id, service_req)
                .await
        })?;

        Ok(FilePresignedUploadResponse {
            file_id: result.file_id,
            upload_url: result.upload_url,
            expires_at: result.expires_at,
            method: result.method,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFilePresignedUpload as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FilePresignedDownloadHandler {
    deps: FileGatewayDeps,
}

impl FilePresignedDownloadHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FilePresignedDownloadHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FilePresignedDownloadRequest>(params)?;
        let service_req = PresignedDownloadRequest {
            bucket: req.bucket,
            file_id: req.file_id,
            expires_in: req.expires_in,
        };

        let result = block_on_app(async {
            let service = self.deps.file_service.read().await;
            service.get_presigned_download_url(service_req).await
        })?;

        Ok(FilePresignedDownloadResponse {
            file_id: result.file_id,
            download_url: result.download_url,
            expires_at: result.expires_at,
            method: result.method,
            direct_url: result.direct_url,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFilePresignedDownload as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FilePresignedMultipartInitHandler {
    deps: FileGatewayDeps,
}

impl FilePresignedMultipartInitHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FilePresignedMultipartInitHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FilePresignedMultipartInitRequest>(params)?;
        let media_metadata = from_proto_media_metadata(req.media_metadata);
        let media_relation = from_proto_media_relation(req.media_relation);
        let app_id = normalized_context_app_id(context);
        if let Err(quota_error) = block_on_billing(
            self.deps
                .billing_checker
                .check_upload_quota(app_id, req.size.max(0) as u64),
        ) {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("file_presigned_multipart_init");
            tracing::warn!(
                app_id,
                error_code = ?denied.code,
                error_message = %denied.message,
                "billing denied file.presignedMultipartInit"
            );
            return Err(quota_error_to_protocol_error(denied));
        }
        let (tenant_id, user_id) = resolve_user_identity(&self.deps, context)?;
        let service_req = PresignedMultipartInitRequest {
            bucket: req.bucket,
            filename: req.filename,
            client_file_id: req.client_file_id,
            size: req.size,
            md5: req.md5,
            encrypt_type: from_proto_encrypt_type(req.encrypt_type),
            encryption_key: req.encryption_key,
            expires_in: req.expires_in,
            media_metadata,
            media_relation,
        };

        let result = block_on_app(async {
            let service = self.deps.file_service.read().await;
            service
                .init_presigned_multipart(user_id, tenant_id, service_req)
                .await
        })?;

        let part_urls = result
            .part_urls
            .into_iter()
            .map(|part| FilePresignedPartUrl {
                part_number: part.part_number,
                upload_url: part.upload_url,
                expires_at: part.expires_at,
            })
            .collect();

        Ok(FilePresignedMultipartInitResponse {
            file_id: result.file_id,
            upload_id: result.upload_id,
            part_size: result.part_size,
            total_parts: result.total_parts,
            part_urls,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFilePresignedMultipartInit as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FilePresignedMultipartRefreshHandler {
    deps: FileGatewayDeps,
}

impl FilePresignedMultipartRefreshHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FilePresignedMultipartRefreshHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<FilePresignedMultipartRefreshRequest>(params)?;
        let service_req = PresignedMultipartRefreshRequest {
            bucket: req.bucket,
            file_id: req.file_id,
            upload_id: req.upload_id,
            part_numbers: req.part_numbers,
            expires_in: req.expires_in,
        };

        let result = block_on_app(async {
            let service = self.deps.file_service.read().await;
            service.refresh_presigned_multipart_urls(service_req).await
        })?;

        let part_urls = result
            .part_urls
            .into_iter()
            .map(|part| FilePresignedPartUrl {
                part_number: part.part_number,
                upload_url: part.upload_url,
                expires_at: part.expires_at,
            })
            .collect();

        Ok(FilePresignedMultipartRefreshResponse {
            file_id: result.file_id,
            upload_id: result.upload_id,
            part_urls,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFilePresignedMultipartRefresh as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FileConfirmUploadHandler {
    deps: FileGatewayDeps,
}

impl FileConfirmUploadHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileConfirmUploadHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        #[cfg(not(feature = "database"))]
        let _ = params;

        #[cfg(not(feature = "database"))]
        {
            let _ = &self.deps;
            return Err(ProtocolError::RpcError {
                code: 501,
                message: "confirm upload requires database feature".to_string(),
            });
        }

        #[cfg(feature = "database")]
        {
            let req = decode_params::<FileConfirmUploadRequest>(params)?;
            let service_req = ConfirmUploadRequest {
                bucket: req.bucket,
                file_id: req.file_id,
                etag: req.etag,
                media_metadata: from_proto_media_metadata(req.media_metadata),
                media_relation: from_proto_media_relation(req.media_relation),
            };
            let result = block_on_app(async {
                let service = self.deps.file_service.read().await;
                service.confirm_upload(service_req).await
            })?;

            Ok(FileConfirmUploadResponse {
                file_id: result.file_id,
                status: "completed".to_string(),
                message: Some(result.storage_path),
            }
            .encode_to_vec())
        }
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileConfirmUpload as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub struct FileConfirmMultipartHandler {
    deps: FileGatewayDeps,
}

impl FileConfirmMultipartHandler {
    fn new(deps: FileGatewayDeps) -> Self {
        Self { deps }
    }
}

impl RpcHandler for FileConfirmMultipartHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        #[cfg(not(feature = "database"))]
        let _ = params;

        #[cfg(not(feature = "database"))]
        {
            let _ = &self.deps;
            return Err(ProtocolError::RpcError {
                code: 501,
                message: "confirm multipart requires database feature".to_string(),
            });
        }

        #[cfg(feature = "database")]
        {
            let req = decode_params::<FileConfirmMultipartRequest>(params)?;
            let service_req = ConfirmMultipartRequest {
                bucket: req.bucket,
                file_id: req.file_id,
                upload_id: req.upload_id,
                parts: to_part_info_dto(req.parts),
                media_metadata: from_proto_media_metadata(req.media_metadata),
                media_relation: from_proto_media_relation(req.media_relation),
            };
            let result = block_on_app(async {
                let service = self.deps.file_service.read().await;
                service.confirm_multipart(service_req).await
            })?;

            Ok(FileConfirmMultipartResponse {
                file_id: result.file_id,
                status: "completed".to_string(),
                message: Some(result.storage_path),
            }
            .encode_to_vec())
        }
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileConfirmMultipart as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

pub fn register_file_handlers(
    registry: &mut MethodRegistry,
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
) {
    register_file_handlers_with_billing(
        registry,
        file_service,
        connection_manager,
        user_repo,
        Arc::new(NoOpBillingChecker),
    );
}

pub fn register_file_handlers_with_billing(
    registry: &mut MethodRegistry,
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
    billing_checker: Arc<dyn BillingChecker>,
) {
    let deps = FileGatewayDeps {
        file_service,
        connection_manager,
        user_repo,
        billing_checker,
    };

    let handlers: Vec<(MethodMeta, Box<dyn RpcHandler>)> = vec![
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileGetFsConfig as i32,
                name: "file.getFsConfig".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileGetFsConfigHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileCheckMd5 as i32,
                name: "file.checkMd5".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileCheckMd5Handler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileUpload as i32,
                name: "file.upload".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileUploadHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileDownload as i32,
                name: "file.download".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileDownloadHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileMultipartInit as i32,
                name: "file.multipartInit".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileMultipartInitHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileMultipartUploadPart as i32,
                name: "file.multipartUploadPart".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileMultipartUploadPartHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileMultipartComplete as i32,
                name: "file.multipartComplete".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileMultipartCompleteHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileMultipartAbort as i32,
                name: "file.multipartAbort".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileMultipartAbortHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFilePresignedUpload as i32,
                name: "file.presignedUpload".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FilePresignedUploadHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFilePresignedDownload as i32,
                name: "file.presignedDownload".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FilePresignedDownloadHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFilePresignedMultipartInit as i32,
                name: "file.presignedMultipartInit".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FilePresignedMultipartInitHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFilePresignedMultipartRefresh as i32,
                name: "file.presignedMultipartRefresh".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FilePresignedMultipartRefreshHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileConfirmUpload as i32,
                name: "file.confirmUpload".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileConfirmUploadHandler::new(deps.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFileConfirmMultipart as i32,
                name: "file.confirmMultipart".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FileConfirmMultipartHandler::new(deps)),
        ),
    ];

    for (meta, handler) in handlers {
        registry.register(meta, handler);
    }
}
