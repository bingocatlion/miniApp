//! upload.* 协议兼容处理器
//!
//! 目标：将 legacy `upload.*` RPC 路径复用到现有 FileService + StorageBackend，
//! 避免继续走 misc stub 软成功分支。

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

use base64::{
    engine::general_purpose::{
        STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD,
    },
    Engine as _,
};
use chrono::Utc;
use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::file_hash::Kind as FileHashKind;
use im_protocol::protocol::input_file_location::Kind as InputFileLocationKind;
use im_protocol::protocol::input_web_file_location::Kind as InputWebFileLocationKind;
use im_protocol::protocol::storage_file_type::Kind as StorageFileTypeKind;
use im_protocol::protocol::upload_cdn_file::Kind as UploadCdnFileKind;
use im_protocol::protocol::upload_file::Kind as UploadFileKind;
use im_protocol::protocol::upload_web_file::Kind as UploadWebFileKind;
use im_protocol::protocol::{
    ApiMethodId, FileHash, FileHashCtor, StorageFileType, StorageFileUnknownCtor, UploadCdnFile,
    UploadCdnFileCtor, UploadFile, UploadFileCtor, UploadGetCdnFileHashesRequest,
    UploadGetCdnFileHashesResponse, UploadGetCdnFileRequest, UploadGetCdnFileResponse,
    UploadGetFileHashesRequest, UploadGetFileHashesResponse, UploadGetFileRequest,
    UploadGetFileResponse, UploadGetWebFileRequest, UploadGetWebFileResponse,
    UploadReuploadCdnFileRequest, UploadReuploadCdnFileResponse, UploadSaveBigFilePartRequest,
    UploadSaveBigFilePartResponse, UploadSaveFilePartRequest, UploadSaveFilePartResponse,
    UploadWebFile, UploadWebFileCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;
use tokio::io::AsyncReadExt;
use tokio::sync::RwLock;

use crate::errors::{AppError, ErrorCode};
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::models::file::{
    generate_file_id, AttachmentEncryptType, CompleteMultipartRequest, FileContentType,
    InitMultipartRequest, PartInfoDto, UploadPartRequest,
};
use crate::repository::{RepositoryError, UserRepository};
use crate::services::file::FileService;

#[derive(Clone)]
struct UploadCompatDeps {
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
}

#[derive(Debug, Clone)]
struct MultipartCompatSession {
    backend_file_id: String,
    upload_id: String,
    bucket: String,
    part_size: u64,
    total_parts: Option<i32>,
    parts: HashMap<i32, PartInfoDto>,
}

#[derive(Default)]
struct UploadCompatState {
    sessions: HashMap<String, MultipartCompatSession>,
    client_to_backend_file_id: HashMap<String, String>,
}

const CDN_HASH_CHUNK_SIZE: i32 = 128 * 1024;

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

fn decode_params<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

fn require_protocol_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

fn resolve_user_id(deps: &UploadCompatDeps, context: &RpcContext) -> ProtocolResult<i64> {
    let protocol_user_id = require_protocol_user_id(context)?;
    let user_id = deps
        .connection_manager
        .get_user_id_by_protocol_id(protocol_user_id)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 404,
            message: "protocol user mapping not found".to_string(),
        })?;

    let user_exists = block_on_repo(deps.user_repo.find_by_id(user_id))?.is_some();
    if !user_exists {
        return Err(ProtocolError::RpcError {
            code: 404,
            message: "user not found".to_string(),
        });
    }

    Ok(user_id)
}

/// Tenant and user id of the caller; files are tenant-scoped (f2 task 6.15).
fn resolve_user_tenant(
    deps: &UploadCompatDeps,
    context: &RpcContext,
) -> ProtocolResult<(Uuid, i64)> {
    let user_id = resolve_user_id(deps, context)?;
    let user = block_on_repo(deps.user_repo.find_by_id(user_id))?.ok_or_else(|| {
        ProtocolError::RpcError {
            code: 404,
            message: "user not found".to_string(),
        }
    })?;
    Ok((user.tenant_id, user_id))
}

fn pick_upload_bucket(fs_buckets: &[String]) -> String {
    for preferred in ["default", "public", "private"] {
        if fs_buckets.iter().any(|candidate| candidate == preferred) {
            return preferred.to_string();
        }
    }
    fs_buckets
        .first()
        .cloned()
        .unwrap_or_else(|| "default".to_string())
}

fn candidate_download_buckets(fs_buckets: &[String]) -> Vec<String> {
    let mut candidates = Vec::new();
    for fixed in ["default", "public", "private"] {
        if !candidates.iter().any(|item| item == fixed) {
            candidates.push(fixed.to_string());
        }
    }
    for bucket in fs_buckets {
        if !bucket.is_empty() && !candidates.iter().any(|item| item == bucket) {
            candidates.push(bucket.clone());
        }
    }
    candidates
}

fn extract_file_id_from_location(
    location: &im_protocol::protocol::InputFileLocation,
) -> Option<String> {
    match &location.kind {
        Some(InputFileLocationKind::InputEncryptedFileLocation(v)) => {
            (!v.id.is_empty()).then(|| v.id.clone())
        }
        Some(InputFileLocationKind::InputDocumentFileLocation(v)) => {
            (!v.id.is_empty()).then(|| v.id.clone())
        }
        Some(InputFileLocationKind::InputSecureFileLocation(v)) => {
            (!v.id.is_empty()).then(|| v.id.clone())
        }
        Some(InputFileLocationKind::InputPhotoFileLocation(v)) => {
            (!v.id.is_empty()).then(|| v.id.clone())
        }
        Some(InputFileLocationKind::InputPhotoLegacyFileLocation(v)) => {
            (!v.id.is_empty()).then(|| v.id.clone())
        }
        Some(InputFileLocationKind::InputPeerPhotoFileLocation(v)) => {
            (!v.photo_id.is_empty()).then(|| v.photo_id.clone())
        }
        Some(InputFileLocationKind::InputFileLocation(v)) => {
            (!v.volume_id.is_empty()).then(|| v.volume_id.clone())
        }
        _ => None,
    }
}

fn parse_file_id_from_web_url(url: &str) -> Option<String> {
    let path = if let Some(scheme_pos) = url.find("://") {
        let after_scheme = &url[(scheme_pos + 3)..];
        if let Some(path_start) = after_scheme.find('/') {
            let with_query = &after_scheme[path_start..];
            with_query
                .split('?')
                .next()
                .unwrap_or(with_query)
                .to_string()
        } else {
            "/".to_string()
        }
    } else {
        url.split('?').next().unwrap_or(url).to_string()
    };

    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    if segments.len() >= 4
        && segments[0] == "api"
        && segments[1] == "fs"
        && segments[2] == "download"
        && !segments[3].is_empty()
    {
        return Some(segments[3].to_string());
    }

    if segments.len() >= 5
        && segments[0] == "api"
        && segments[1] == "v1"
        && segments[2] == "files"
        && segments[4] == "download"
        && !segments[3].is_empty()
    {
        return Some(segments[3].to_string());
    }

    None
}

fn push_distinct_non_empty_candidate(candidates: &mut Vec<String>, candidate: String) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return;
    }

    if candidates.iter().any(|existing| existing == trimmed) {
        return;
    }

    candidates.push(trimmed.to_string());
}

fn token_candidate_strings(file_token: &[u8]) -> Vec<String> {
    let mut candidates = Vec::new();

    if let Ok(raw) = std::str::from_utf8(file_token) {
        push_distinct_non_empty_candidate(&mut candidates, raw.to_string());
        if let Ok(decoded) = BASE64_URL_SAFE_NO_PAD.decode(raw) {
            if let Ok(decoded_utf8) = String::from_utf8(decoded) {
                push_distinct_non_empty_candidate(&mut candidates, decoded_utf8);
            }
        }
        if let Ok(decoded) = BASE64_STANDARD.decode(raw) {
            if let Ok(decoded_utf8) = String::from_utf8(decoded) {
                push_distinct_non_empty_candidate(&mut candidates, decoded_utf8);
            }
        }
    }

    candidates
}

fn parse_file_id_candidates_from_token(file_token: &[u8]) -> Vec<String> {
    let token_candidates = token_candidate_strings(file_token);
    let mut file_id_candidates = Vec::new();

    for candidate in token_candidates {
        if let Some(parsed) = parse_file_id_from_web_url(&candidate) {
            push_distinct_non_empty_candidate(&mut file_id_candidates, parsed);
        }
        push_distinct_non_empty_candidate(&mut file_id_candidates, candidate);
    }

    file_id_candidates
}

fn build_file_hash(offset: i64, bytes: &[u8]) -> FileHash {
    let digest = md5::compute(bytes);
    FileHash {
        kind: Some(FileHashKind::FileHash(FileHashCtor {
            offset,
            limit: bytes.len() as i32,
            hash: digest.0.to_vec(),
        })),
    }
}

fn unknown_file_type() -> StorageFileType {
    StorageFileType {
        kind: Some(StorageFileTypeKind::StorageFileUnknown(
            StorageFileUnknownCtor {},
        )),
    }
}

fn current_unix_time_i32() -> i32 {
    let ts = Utc::now().timestamp();
    if ts > i64::from(i32::MAX) {
        i32::MAX
    } else if ts < i64::from(i32::MIN) {
        i32::MIN
    } else {
        ts as i32
    }
}

fn sort_parts(parts: &HashMap<i32, PartInfoDto>) -> Vec<PartInfoDto> {
    let mut items: Vec<PartInfoDto> = parts.values().cloned().collect();
    items.sort_by_key(|item| item.part_number);
    items
}

struct UploadSaveFilePartCompatHandler {
    deps: UploadCompatDeps,
    state: Arc<Mutex<UploadCompatState>>,
}

impl UploadSaveFilePartCompatHandler {
    fn new(deps: UploadCompatDeps, state: Arc<Mutex<UploadCompatState>>) -> Self {
        Self { deps, state }
    }

    fn get_or_create_session(
        &self,
        tenant_id: Uuid,
        user_id: i64,
        client_file_id: &str,
    ) -> ProtocolResult<MultipartCompatSession> {
        if let Ok(guard) = self.state.lock() {
            if let Some(session) = guard.sessions.get(client_file_id) {
                return Ok(session.clone());
            }
        }

        let (bucket, init) = block_on_app(async {
            let service = self.deps.file_service.read().await;
            let fs = service.get_fs_config();
            let fs_buckets: Vec<String> = fs.buckets.into_iter().map(|item| item.name).collect();
            let bucket = pick_upload_bucket(&fs_buckets);
            let init = service
                .init_multipart(
                    user_id,
                    tenant_id,
                    InitMultipartRequest {
                        bucket: bucket.clone(),
                        filename: format!("upload_compat_{}", client_file_id),
                        client_file_id: generate_file_id(
                            crate::services::file::file_id_namespace(),
                            user_id,
                            AttachmentEncryptType::None,
                            FileContentType::Unknown,
                            &bucket,
                        ),
                        size: 1,
                        encrypt_type: Default::default(),
                        md5: None,
                        encryption_key: None,
                        media_metadata: None,
                        media_relation: None,
                    },
                )
                .await?;
            Ok((bucket, init))
        })?;

        let created = MultipartCompatSession {
            backend_file_id: init.file_id.clone(),
            upload_id: init.upload_id.clone(),
            bucket,
            part_size: init.part_size.max(1),
            total_parts: None,
            parts: HashMap::new(),
        };

        if let Ok(mut guard) = self.state.lock() {
            guard
                .client_to_backend_file_id
                .insert(client_file_id.to_string(), init.file_id);
            guard
                .sessions
                .entry(client_file_id.to_string())
                .or_insert_with(|| created.clone());
        }

        Ok(created)
    }

    fn update_part_and_maybe_complete(
        &self,
        client_file_id: &str,
        part: PartInfoDto,
        bytes_len: usize,
        total_parts: Option<i32>,
        allow_short_chunk_completion: bool,
    ) -> Option<CompleteMultipartRequest> {
        let mut guard = self.state.lock().ok()?;
        let session = guard.sessions.get_mut(client_file_id)?;
        if let Some(total) = total_parts {
            if total > 0 {
                session.total_parts = Some(total);
            }
        }

        session.parts.insert(part.part_number, part);
        let part_size = session.part_size as usize;
        let reached_total = session
            .total_parts
            .map(|total| total > 0 && session.parts.len() as i32 >= total)
            .unwrap_or(false);
        let likely_last_chunk = bytes_len < part_size;
        let should_complete = reached_total || (allow_short_chunk_completion && likely_last_chunk);

        if !should_complete {
            return None;
        }

        let backend_file_id = session.backend_file_id.clone();
        let request = CompleteMultipartRequest {
            file_id: backend_file_id.clone(),
            upload_id: session.upload_id.clone(),
            bucket: session.bucket.clone(),
            parts: sort_parts(&session.parts),
        };

        guard
            .client_to_backend_file_id
            .insert(client_file_id.to_string(), backend_file_id);
        guard.sessions.remove(client_file_id);
        Some(request)
    }
}

impl RpcHandler for UploadSaveFilePartCompatHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadSaveFilePartRequest>(params)?;
        let client_file_id = req.file_id.trim().to_string();
        if client_file_id.is_empty() || req.file_part < 0 || req.bytes.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file_id/file_part/bytes are required".to_string(),
            });
        }

        let (tenant_id, user_id) = resolve_user_tenant(&self.deps, context)?;
        let session = self.get_or_create_session(tenant_id, user_id, &client_file_id)?;

        let upload_req = UploadPartRequest {
            file_id: session.backend_file_id.clone(),
            upload_id: session.upload_id.clone(),
            part_number: req.file_part + 1,
        };

        let part = block_on_app(async {
            let service = self.deps.file_service.read().await;
            service.upload_part(upload_req, req.bytes.clone()).await
        })?;

        if let Some(complete_req) =
            self.update_part_and_maybe_complete(&client_file_id, part, req.bytes.len(), None, true)
        {
            let _ = block_on_app(async {
                let service = self.deps.file_service.read().await;
                service.complete_multipart(complete_req).await
            })?;
        }

        Ok(UploadSaveFilePartResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadSavefilepart as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

struct UploadSaveBigFilePartCompatHandler {
    inner: UploadSaveFilePartCompatHandler,
}

impl UploadSaveBigFilePartCompatHandler {
    fn new(deps: UploadCompatDeps, state: Arc<Mutex<UploadCompatState>>) -> Self {
        Self {
            inner: UploadSaveFilePartCompatHandler::new(deps, state),
        }
    }
}

impl RpcHandler for UploadSaveBigFilePartCompatHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadSaveBigFilePartRequest>(params)?;
        let client_file_id = req.file_id.trim().to_string();
        if client_file_id.is_empty()
            || req.file_part < 0
            || req.file_total_parts <= 0
            || req.bytes.is_empty()
        {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file_id/file_part/file_total_parts/bytes are required".to_string(),
            });
        }

        let (tenant_id, user_id) = resolve_user_tenant(&self.inner.deps, context)?;
        let session = self
            .inner
            .get_or_create_session(tenant_id, user_id, &client_file_id)?;

        let upload_req = UploadPartRequest {
            file_id: session.backend_file_id.clone(),
            upload_id: session.upload_id.clone(),
            part_number: req.file_part + 1,
        };

        let part = block_on_app(async {
            let service = self.inner.deps.file_service.read().await;
            service.upload_part(upload_req, req.bytes.clone()).await
        })?;

        if let Some(complete_req) = self.inner.update_part_and_maybe_complete(
            &client_file_id,
            part,
            req.bytes.len(),
            Some(req.file_total_parts),
            false,
        ) {
            let _ = block_on_app(async {
                let service = self.inner.deps.file_service.read().await;
                service.complete_multipart(complete_req).await
            })?;
        }

        Ok(UploadSaveBigFilePartResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadSavebigfilepart as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

struct UploadGetFileCompatHandler {
    deps: UploadCompatDeps,
    state: Arc<Mutex<UploadCompatState>>,
}

impl UploadGetFileCompatHandler {
    fn new(deps: UploadCompatDeps, state: Arc<Mutex<UploadCompatState>>) -> Self {
        Self { deps, state }
    }

    fn resolve_backend_file_id(&self, candidate: &str) -> String {
        if let Ok(guard) = self.state.lock() {
            if let Some(mapped) = guard.client_to_backend_file_id.get(candidate) {
                return mapped.clone();
            }
        }
        candidate.to_string()
    }

    fn download_range(
        &self,
        user_id: i64,
        file_id: &str,
        offset: i64,
        limit: i32,
    ) -> ProtocolResult<Vec<u8>> {
        let fs_buckets = block_on_app(async {
            let service = self.deps.file_service.read().await;
            Ok(service
                .get_fs_config()
                .buckets
                .into_iter()
                .map(|bucket| bucket.name)
                .collect::<Vec<_>>())
        })?;
        let candidates = candidate_download_buckets(&fs_buckets);
        let end = offset
            .saturating_add(i64::from(limit))
            .saturating_sub(1)
            .max(offset);

        let mut last_err: Option<ProtocolError> = None;
        for bucket in candidates {
            let attempt = block_on_app(async {
                let service = self.deps.file_service.read().await;
                let mut range = service
                    .download_file_range(user_id, file_id, &bucket, offset, end)
                    .await?;
                let mut data = Vec::new();
                range.stream.read_to_end(&mut data).await.map_err(|e| {
                    AppError::with_message(ErrorCode::ServiceUnavailable, e.to_string())
                })?;
                Ok(data)
            });
            match attempt {
                Ok(bytes) => return Ok(bytes),
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| ProtocolError::RpcError {
            code: 404,
            message: "file not found".to_string(),
        }))
    }
}

impl RpcHandler for UploadGetFileCompatHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadGetFileRequest>(params)?;
        if req.limit <= 0 || req.offset < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "location/offset/limit are required".to_string(),
            });
        }
        let location = req.location.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "location is required".to_string(),
        })?;
        let raw_file_id =
            extract_file_id_from_location(&location).ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "location does not contain backend file_id".to_string(),
            })?;
        let backend_file_id = self.resolve_backend_file_id(&raw_file_id);
        let user_id = resolve_user_id(&self.deps, context)?;
        let bytes = self.download_range(user_id, &backend_file_id, req.offset, req.limit)?;

        let upload_file = UploadFile {
            kind: Some(UploadFileKind::UploadFile(UploadFileCtor {
                r#type: Some(unknown_file_type()),
                mtime: current_unix_time_i32(),
                bytes,
            })),
        };

        Ok(UploadGetFileResponse {
            result: Some(upload_file),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadGetfile as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

struct UploadGetWebFileCompatHandler {
    deps: UploadCompatDeps,
    state: Arc<Mutex<UploadCompatState>>,
}

impl UploadGetWebFileCompatHandler {
    fn new(deps: UploadCompatDeps, state: Arc<Mutex<UploadCompatState>>) -> Self {
        Self { deps, state }
    }
}

impl RpcHandler for UploadGetWebFileCompatHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadGetWebFileRequest>(params)?;
        if req.limit <= 0 || req.offset < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "location/offset/limit are required".to_string(),
            });
        }
        let location = req.location.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "location is required".to_string(),
        })?;

        let raw_file_id = match location.kind {
            Some(InputWebFileLocationKind::InputWebFileLocation(loc)) => {
                parse_file_id_from_web_url(&loc.url)
            }
            _ => None,
        }
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "inputWebFileLocation.url does not contain supported file path".to_string(),
        })?;

        let get_file_handler =
            UploadGetFileCompatHandler::new(self.deps.clone(), Arc::clone(&self.state));
        let backend_file_id = get_file_handler.resolve_backend_file_id(&raw_file_id);
        let user_id = resolve_user_id(&self.deps, context)?;
        let bytes = get_file_handler.download_range(
            user_id,
            &backend_file_id,
            i64::from(req.offset),
            req.limit,
        )?;

        let upload_web_file = UploadWebFile {
            kind: Some(UploadWebFileKind::UploadWebFile(UploadWebFileCtor {
                size: bytes.len() as i32,
                mime_type: "application/octet-stream".to_string(),
                file_type: Some(unknown_file_type()),
                mtime: current_unix_time_i32(),
                bytes,
            })),
        };

        Ok(UploadGetWebFileResponse {
            result: Some(upload_web_file),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadGetwebfile as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

struct UploadGetFileHashesCompatHandler;

impl RpcHandler for UploadGetFileHashesCompatHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadGetFileHashesRequest>(params)?;
        if req.location.is_none() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "location is required".to_string(),
            });
        }
        Ok(UploadGetFileHashesResponse {
            result: Vec::<FileHash>::new(),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadGetfilehashes as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct UploadGetCdnFileCompatHandler {
    deps: UploadCompatDeps,
    state: Arc<Mutex<UploadCompatState>>,
}

impl UploadGetCdnFileCompatHandler {
    fn new(deps: UploadCompatDeps, state: Arc<Mutex<UploadCompatState>>) -> Self {
        Self { deps, state }
    }
}

impl RpcHandler for UploadGetCdnFileCompatHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadGetCdnFileRequest>(params)?;
        if req.file_token.is_empty() || req.limit <= 0 || req.offset < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file_token/offset/limit are required".to_string(),
            });
        }

        let file_id_candidates = parse_file_id_candidates_from_token(&req.file_token);
        if file_id_candidates.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file_token does not contain supported file identifier".to_string(),
            });
        }
        let get_file_handler =
            UploadGetFileCompatHandler::new(self.deps.clone(), Arc::clone(&self.state));
        let user_id = resolve_user_id(&self.deps, context)?;
        let mut last_err: Option<ProtocolError> = None;
        let mut bytes: Option<Vec<u8>> = None;

        for raw_file_id in file_id_candidates {
            let backend_file_id = get_file_handler.resolve_backend_file_id(&raw_file_id);
            match get_file_handler.download_range(user_id, &backend_file_id, req.offset, req.limit)
            {
                Ok(payload) => {
                    bytes = Some(payload);
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }

        let bytes = bytes.ok_or_else(|| {
            last_err.unwrap_or(ProtocolError::RpcError {
                code: 404,
                message: "File not found".to_string(),
            })
        })?;

        let result = UploadCdnFile {
            kind: Some(UploadCdnFileKind::UploadCdnFile(UploadCdnFileCtor {
                bytes,
            })),
        };

        Ok(UploadGetCdnFileResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadGetcdnfile as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct UploadReuploadCdnFileCompatHandler;

impl RpcHandler for UploadReuploadCdnFileCompatHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadReuploadCdnFileRequest>(params)?;
        if req.file_token.is_empty() || req.request_token.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file_token/request_token are required".to_string(),
            });
        }

        Ok(UploadReuploadCdnFileResponse {
            result: Vec::<FileHash>::new(),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadReuploadcdnfile as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct UploadGetCdnFileHashesCompatHandler {
    deps: UploadCompatDeps,
    state: Arc<Mutex<UploadCompatState>>,
}

impl UploadGetCdnFileHashesCompatHandler {
    fn new(deps: UploadCompatDeps, state: Arc<Mutex<UploadCompatState>>) -> Self {
        Self { deps, state }
    }
}

impl RpcHandler for UploadGetCdnFileHashesCompatHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = decode_params::<UploadGetCdnFileHashesRequest>(params)?;
        if req.file_token.is_empty() || req.offset < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file_token/offset are required".to_string(),
            });
        }

        let file_id_candidates = parse_file_id_candidates_from_token(&req.file_token);
        if file_id_candidates.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file_token does not contain supported file identifier".to_string(),
            });
        }
        let get_file_handler =
            UploadGetFileCompatHandler::new(self.deps.clone(), Arc::clone(&self.state));
        let user_id = resolve_user_id(&self.deps, context)?;
        let mut last_err: Option<ProtocolError> = None;
        let mut bytes: Option<Vec<u8>> = None;

        for raw_file_id in file_id_candidates {
            let backend_file_id = get_file_handler.resolve_backend_file_id(&raw_file_id);
            match get_file_handler.download_range(
                user_id,
                &backend_file_id,
                req.offset,
                CDN_HASH_CHUNK_SIZE,
            ) {
                Ok(payload) => {
                    bytes = Some(payload);
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }

        let bytes = bytes.ok_or_else(|| {
            last_err.unwrap_or(ProtocolError::RpcError {
                code: 404,
                message: "File not found".to_string(),
            })
        })?;

        let result = if bytes.is_empty() {
            Vec::new()
        } else {
            vec![build_file_hash(req.offset, &bytes)]
        };

        Ok(UploadGetCdnFileHashesResponse { result }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUploadGetcdnfilehashes as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub fn register_upload_compat_handlers(
    registry: &mut MethodRegistry,
    file_service: Arc<RwLock<FileService>>,
    connection_manager: Arc<ConnectionManager>,
    user_repo: Arc<dyn UserRepository>,
) {
    let deps = UploadCompatDeps {
        file_service,
        connection_manager,
        user_repo,
    };
    let state = Arc::new(Mutex::new(UploadCompatState::default()));

    let handlers: Vec<(MethodMeta, Box<dyn RpcHandler>)> = vec![
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadSavefilepart as i32,
                name: "upload.saveFilePart".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadSaveFilePartCompatHandler::new(
                deps.clone(),
                Arc::clone(&state),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadSavebigfilepart as i32,
                name: "upload.saveBigFilePart".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadSaveBigFilePartCompatHandler::new(
                deps.clone(),
                Arc::clone(&state),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadGetfile as i32,
                name: "upload.getFile".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadGetFileCompatHandler::new(
                deps.clone(),
                Arc::clone(&state),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadGetwebfile as i32,
                name: "upload.getWebFile".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadGetWebFileCompatHandler::new(
                deps.clone(),
                Arc::clone(&state),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadGetfilehashes as i32,
                name: "upload.getFileHashes".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadGetFileHashesCompatHandler),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadGetcdnfile as i32,
                name: "upload.getCdnFile".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadGetCdnFileCompatHandler::new(
                deps.clone(),
                Arc::clone(&state),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadReuploadcdnfile as i32,
                name: "upload.reuploadCdnFile".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadReuploadCdnFileCompatHandler),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiUploadGetcdnfilehashes as i32,
                name: "upload.getCdnFileHashes".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(UploadGetCdnFileHashesCompatHandler::new(
                deps.clone(),
                Arc::clone(&state),
            )),
        ),
    ];

    for (meta, handler) in handlers {
        registry.register(meta, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        BucketConfig, BucketPolicy, FileSystemConfig, LocalStorageConfig, S3StorageConfig,
        StorageModeConfig, UploadLimitsConfig,
    };
    use crate::models::file::{
        generate_file_id, AttachmentEncryptType, FileContentType, UploadRequest,
    };
    use crate::repository::{
        FileEntity, FileFilter, FileRepository, NewFileEntity, PagedResult, Pagination,
        UpdateFileEntity, UserEntity, UserFilter,
    };
    use crate::storage::{LocalStorageBackend, StorageBackend};
    use async_trait::async_trait;
    use chrono::Utc;
    use im_protocol::protocol::{
        file_hash::Kind as FileHashKind, input_file_location::Kind as InputFileLocationKind,
        input_web_file_location::Kind as InputWebFileLocationKind, InputDocumentFileLocationCtor,
        InputFileLocation, InputWebFileLocation, InputWebFileLocationCtor,
        UploadGetCdnFileHashesRequest, UploadGetCdnFileHashesResponse, UploadGetCdnFileRequest,
        UploadGetCdnFileResponse, UploadGetFileResponse, UploadGetWebFileResponse,
        UploadReuploadCdnFileRequest, UploadReuploadCdnFileResponse,
    };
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
        deps: UploadCompatDeps,
        state: Arc<Mutex<UploadCompatState>>,
    }

    fn test_context(method_id: i32) -> RpcContext {
        RpcContext::builder()
            .connection_id("upload-compat-test".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(1001))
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

        let file_repo: Arc<dyn FileRepository> = Arc::new(StubFileRepo::default());
        let file_service = Arc::new(RwLock::new(FileService::new(
            storage_backend,
            fs_config,
            file_repo,
            None,
        )));

        let user_repo = Arc::new(StubUserRepo::default());
        user_repo.insert(UserEntity {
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
        });

        let connection_manager = Arc::new(ConnectionManager::new());
        connection_manager.set_protocol_user_id(1001_i64, 1001_i64);

        let deps = UploadCompatDeps {
            file_service,
            connection_manager,
            user_repo,
        };
        let state = Arc::new(Mutex::new(UploadCompatState::default()));

        TestHarness {
            _temp_dir: temp_dir,
            deps,
            state,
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

    #[test]
    fn parse_file_id_from_supported_urls() {
        assert_eq!(
            parse_file_id_from_web_url("/api/fs/download/file_a"),
            Some("file_a".to_string())
        );
        assert_eq!(
            parse_file_id_from_web_url("https://x.y/api/fs/download/file_b?token=1"),
            Some("file_b".to_string())
        );
        assert_eq!(
            parse_file_id_from_web_url("/api/v1/files/file_c/download"),
            Some("file_c".to_string())
        );
        assert_eq!(
            parse_file_id_from_web_url("https://x.y/api/v1/files/file_d/download?x=1"),
            Some("file_d".to_string())
        );
        assert_eq!(parse_file_id_from_web_url("/unsupported/path"), None);
    }

    #[tokio::test]
    async fn upload_get_file_reads_input_document_location() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;
        let handler =
            UploadGetFileCompatHandler::new(harness.deps.clone(), Arc::clone(&harness.state));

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

        let response_bytes = handler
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
        let handler =
            UploadGetWebFileCompatHandler::new(harness.deps.clone(), Arc::clone(&harness.state));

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

        let response_bytes = handler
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
        let handler = UploadSaveBigFilePartCompatHandler::new(
            harness.deps.clone(),
            Arc::clone(&harness.state),
        );
        let context = test_context(ApiMethodId::ApiUploadSavebigfilepart as i32);

        let first = UploadSaveBigFilePartRequest {
            file_id: "client-big-file-id".to_string(),
            file_part: 0,
            file_total_parts: 2,
            bytes: b"ab".to_vec(),
        };
        handler
            .handle(&context, &first.encode_to_vec())
            .expect("first part should succeed");
        {
            let guard = harness.state.lock().expect("lock poisoned");
            assert!(
                guard.sessions.contains_key("client-big-file-id"),
                "multipart session should remain open after first big part"
            );
        }

        let second = UploadSaveBigFilePartRequest {
            file_id: "client-big-file-id".to_string(),
            file_part: 1,
            file_total_parts: 2,
            bytes: b"cd".to_vec(),
        };
        handler
            .handle(&context, &second.encode_to_vec())
            .expect("second part should succeed");

        let backend_file_id = {
            let guard = harness.state.lock().expect("lock poisoned");
            assert!(
                !guard.sessions.contains_key("client-big-file-id"),
                "multipart session should be removed after completion"
            );
            guard
                .client_to_backend_file_id
                .get("client-big-file-id")
                .cloned()
                .expect("client file id should map to backend file id")
        };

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
        let handler =
            UploadSaveFilePartCompatHandler::new(harness.deps.clone(), Arc::clone(&harness.state));
        let context = test_context(ApiMethodId::ApiUploadSavefilepart as i32);

        let request = UploadSaveFilePartRequest {
            file_id: "client-short-file-id".to_string(),
            file_part: 0,
            bytes: b"xy".to_vec(),
        };

        handler
            .handle(&context, &request.encode_to_vec())
            .expect("saveFilePart should succeed");

        let backend_file_id = {
            let guard = harness.state.lock().expect("lock poisoned");
            assert!(
                !guard.sessions.contains_key("client-short-file-id"),
                "short chunk should finalize upload session"
            );
            guard
                .client_to_backend_file_id
                .get("client-short-file-id")
                .cloned()
                .expect("client file id should map to backend file id")
        };

        let service = harness.deps.file_service.read().await;
        let payload = service
            .download_file(1001, &backend_file_id, "default")
            .await
            .expect("completed short upload should be downloadable");
        assert_eq!(payload, b"xy".to_vec());
    }

    #[tokio::test]
    async fn upload_get_cdn_file_validates_and_returns_compat_payload() {
        let harness = build_harness().await;
        let file_id = upload_fixture_file(&harness, b"hello").await;
        let handler =
            UploadGetCdnFileCompatHandler::new(harness.deps.clone(), Arc::clone(&harness.state));

        let bad = UploadGetCdnFileRequest {
            file_token: Vec::new(),
            offset: 0,
            limit: 0,
        };
        let bad_result = handler.handle(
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
        let good_bytes = handler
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

    #[test]
    fn upload_reupload_cdn_file_validates_and_returns_empty_hashes() {
        let handler = UploadReuploadCdnFileCompatHandler;

        let bad = UploadReuploadCdnFileRequest {
            file_token: Vec::new(),
            request_token: Vec::new(),
        };
        let bad_result = handler.handle(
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
        let good_bytes = handler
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
        let handler = UploadGetCdnFileHashesCompatHandler::new(
            harness.deps.clone(),
            Arc::clone(&harness.state),
        );

        let request = UploadGetCdnFileHashesRequest {
            file_token: file_id.into_bytes(),
            offset: 0,
        };

        let bytes = handler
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
        let handler =
            UploadGetCdnFileCompatHandler::new(harness.deps.clone(), Arc::clone(&harness.state));

        let encoded = BASE64_URL_SAFE_NO_PAD.encode(file_id.as_bytes());
        let request = UploadGetCdnFileRequest {
            file_token: encoded.into_bytes(),
            offset: 0,
            limit: 5,
        };

        let bytes = handler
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
        let handler = UploadGetCdnFileHashesCompatHandler::new(
            harness.deps.clone(),
            Arc::clone(&harness.state),
        );

        let encoded = BASE64_URL_SAFE_NO_PAD.encode(file_id.as_bytes());
        let request = UploadGetCdnFileHashesRequest {
            file_token: encoded.into_bytes(),
            offset: 0,
        };

        let bytes = handler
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
