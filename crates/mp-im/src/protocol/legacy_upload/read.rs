//! Legacy file ranges and CDN response encoding.

use base64::{
    engine::general_purpose::{
        STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD,
    },
    Engine as _,
};
use chrono::Utc;
use im_protocol::protocol::file_hash::Kind as FileHashKind;
use im_protocol::protocol::input_file_location::Kind as InputFileLocationKind;
use im_protocol::protocol::input_web_file_location::Kind as InputWebFileLocationKind;
use im_protocol::protocol::storage_file_type::Kind as StorageFileTypeKind;
use im_protocol::protocol::upload_cdn_file::Kind as UploadCdnFileKind;
use im_protocol::protocol::upload_file::Kind as UploadFileKind;
use im_protocol::protocol::upload_web_file::Kind as UploadWebFileKind;
use im_protocol::protocol::{
    FileHash, FileHashCtor, StorageFileType, StorageFileUnknownCtor, UploadCdnFile,
    UploadCdnFileCtor, UploadFile, UploadFileCtor, UploadGetCdnFileHashesRequest,
    UploadGetCdnFileHashesResponse, UploadGetCdnFileRequest, UploadGetCdnFileResponse,
    UploadGetFileHashesRequest, UploadGetFileHashesResponse, UploadGetFileRequest,
    UploadGetFileResponse, UploadGetWebFileRequest, UploadGetWebFileResponse,
    UploadReuploadCdnFileRequest, UploadReuploadCdnFileResponse, UploadWebFile, UploadWebFileCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{bad_request, decode, FileTransferActor, LegacyUpload};

const CDN_HASH_CHUNK_SIZE: i32 = 128 * 1024;

/// Orders and deduplicates the compatibility storage buckets.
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

/// Extracts the backend or legacy alias from supported wire selectors.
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

/// Extracts an identifier from either supported legacy download URL.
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

/// Adds one normalized identifier without changing candidate order.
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

/// Reads legacy CDN file tokens in literal and supported base64 representations.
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

/// Builds the ordered object references recognized by compatibility CDN RPCs.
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

/// Encodes the legacy checksum receipt for the bytes returned by storage.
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

/// Uses the established generic type for legacy file responses.
fn unknown_file_type() -> StorageFileType {
    StorageFileType {
        kind: Some(StorageFileTypeKind::StorageFileUnknown(
            StorageFileUnknownCtor {},
        )),
    }
}

/// Returns a Unix timestamp in the compatibility response range.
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

/// Downloads an inclusive range using the original compatibility bucket order.
fn download_range(
    upload: &LegacyUpload,
    actor: FileTransferActor,
    file_id: &str,
    offset: i64,
    limit: i32,
) -> ProtocolResult<Vec<u8>> {
    let buckets = candidate_download_buckets(&upload.host.buckets()?);
    let end = offset
        .saturating_add(i64::from(limit))
        .saturating_sub(1)
        .max(offset);
    let mut last_err = None;
    for bucket in buckets {
        match upload.host.read_range(actor, file_id, &bucket, offset, end) {
            Ok(bytes) => return Ok(bytes),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| ProtocolError::RpcError {
        code: 404,
        message: "file not found".into(),
    }))
}

/// Resolves CDN aliases in order and reads the first available object.
fn read_cdn(
    upload: &LegacyUpload,
    context: &RpcContext,
    token: &[u8],
    offset: i64,
    limit: i32,
) -> ProtocolResult<Vec<u8>> {
    let candidates = parse_file_id_candidates_from_token(token);
    if candidates.is_empty() {
        return Err(bad_request(
            "file_token does not contain supported file identifier",
        ));
    }
    let actor = upload.host.actor(context)?;
    let mut last_err = None;
    for candidate in candidates {
        let file_id = upload.backend_file_id(actor, context, &candidate);
        match download_range(upload, actor, &file_id, offset, limit) {
            Ok(bytes) => return Ok(bytes),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| ProtocolError::RpcError {
        code: 404,
        message: "File not found".into(),
    }))
}

/// Returns bytes for a supported legacy file location.
pub(super) fn get_file(
    upload: &LegacyUpload,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let req: UploadGetFileRequest = decode(params)?;
    if req.limit <= 0 || req.offset < 0 {
        return Err(bad_request("location/offset/limit are required"));
    }
    let location = req
        .location
        .ok_or_else(|| bad_request("location is required"))?;
    let raw_id = extract_file_id_from_location(&location)
        .ok_or_else(|| bad_request("location does not contain backend file_id"))?;
    let actor = upload.host.actor(context)?;
    let file_id = upload.backend_file_id(actor, context, &raw_id);
    let bytes = download_range(upload, actor, &file_id, req.offset, req.limit)?;
    let result = UploadFile {
        kind: Some(UploadFileKind::UploadFile(UploadFileCtor {
            r#type: Some(unknown_file_type()),
            mtime: current_unix_time_i32(),
            bytes,
        })),
    };
    Ok(UploadGetFileResponse {
        result: Some(result),
    }
    .encode_to_vec())
}

/// Reads a supported compatibility download URL through the existing file store.
pub(super) fn get_web_file(
    upload: &LegacyUpload,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let req: UploadGetWebFileRequest = decode(params)?;
    if req.limit <= 0 || req.offset < 0 {
        return Err(bad_request("location/offset/limit are required"));
    }
    let location = req
        .location
        .ok_or_else(|| bad_request("location is required"))?;
    let raw_id = match location.kind {
        Some(InputWebFileLocationKind::InputWebFileLocation(loc)) => {
            parse_file_id_from_web_url(&loc.url)
        }
        _ => None,
    }
    .ok_or_else(|| bad_request("inputWebFileLocation.url does not contain supported file path"))?;
    let actor = upload.host.actor(context)?;
    let file_id = upload.backend_file_id(actor, context, &raw_id);
    let bytes = download_range(upload, actor, &file_id, i64::from(req.offset), req.limit)?;
    let result = UploadWebFile {
        kind: Some(UploadWebFileKind::UploadWebFile(UploadWebFileCtor {
            size: bytes.len() as i32,
            mime_type: "application/octet-stream".into(),
            file_type: Some(unknown_file_type()),
            mtime: current_unix_time_i32(),
            bytes,
        })),
    };
    Ok(UploadGetWebFileResponse {
        result: Some(result),
    }
    .encode_to_vec())
}

/// Validates the legacy location and returns the existing empty hash reply.
pub(super) fn get_file_hashes(
    _: &LegacyUpload,
    _: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let req: UploadGetFileHashesRequest = decode(params)?;
    if req.location.is_none() {
        return Err(bad_request("location is required"));
    }
    Ok(UploadGetFileHashesResponse { result: Vec::new() }.encode_to_vec())
}

/// Returns the requested legacy CDN bytes.
pub(super) fn get_cdn_file(
    upload: &LegacyUpload,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let req: UploadGetCdnFileRequest = decode(params)?;
    if req.file_token.is_empty() || req.limit <= 0 || req.offset < 0 {
        return Err(bad_request("file_token/offset/limit are required"));
    }
    let bytes = read_cdn(upload, context, &req.file_token, req.offset, req.limit)?;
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

/// Validates the opaque reupload tokens and returns the existing empty hash reply.
pub(super) fn reupload_cdn_file(
    _: &LegacyUpload,
    _: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let req: UploadReuploadCdnFileRequest = decode(params)?;
    if req.file_token.is_empty() || req.request_token.is_empty() {
        return Err(bad_request("file_token/request_token are required"));
    }
    Ok(UploadReuploadCdnFileResponse { result: Vec::new() }.encode_to_vec())
}

/// Returns a checksum for up to one legacy CDN chunk.
pub(super) fn get_cdn_file_hashes(
    upload: &LegacyUpload,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let req: UploadGetCdnFileHashesRequest = decode(params)?;
    if req.file_token.is_empty() || req.offset < 0 {
        return Err(bad_request("file_token/offset are required"));
    }
    let bytes = read_cdn(
        upload,
        context,
        &req.file_token,
        req.offset,
        CDN_HASH_CHUNK_SIZE,
    )?;
    let result = if bytes.is_empty() {
        Vec::new()
    } else {
        vec![build_file_hash(req.offset, &bytes)]
    };
    Ok(UploadGetCdnFileHashesResponse { result }.encode_to_vec())
}
#[cfg(test)]
mod tests {
    use super::*;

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
}
